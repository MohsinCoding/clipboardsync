//! A deliberately tiny HTTP/1.1 server. One job: POST /clip syncs clipboards, in whichever
//! direction has something new (see sync.rs):
//!
//!   phone → PC   the posted clip goes on the PC clipboard; response is 204 No Content
//!   PC → phone   response is 200 with the PC clipboard (text/plain or image/png) as the body,
//!                which the shortcut puts on the phone's clipboard
//!   nothing new  204
//!
//! Every non-content response (including errors) has an empty body, so the shortcut's "if the
//! response has any value, copy it" can never paste an error message onto the phone. The outcome
//! is in the `X-Result` header for debugging (`curl -i`).
//!
//! Uploads are accepted when they carry the pairing token (`?t=…` or an `X-Token` header), or
//! come over Tailscale (from a tailnet address AND to this PC's tailnet address), or from
//! localhost. Without the token, nobody else on the same Wi-Fi can write to your clipboard.
//!
//! Accepted bodies:
//!   multipart/form-data  fields "text" and/or "file"   (what the iOS Shortcut sends)
//!   application/json     {"text": "..."}
//!   image/*              raw image bytes
//!   anything else        raw UTF-8 text

use crate::{json, tailnet};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::Arc;
use std::time::Duration;

const MAX_BODY: usize = 100 * 1024 * 1024; // full-res photos can be big
const MAX_HEAD: u64 = 64 * 1024;

/// What the phone posted: its clipboard as text, and/or as image bytes.
pub struct Incoming {
    pub text: Option<String>,
    pub image: Option<Vec<u8>>,
}

pub enum Outcome {
    /// The phone's clip is now on the PC clipboard.
    ToPc { image: bool },
    /// Send the PC's clipboard back to the phone.
    ToPhone { content_type: &'static str, body: Vec<u8>, image: bool },
    NothingNew,
    ClipboardBusy,
}

pub type Handler = Arc<dyn Fn(Incoming) -> Outcome + Send + Sync>;

/// Listens on the first of `ports` that's free (falling back to any port Windows picks) and
/// returns the one it got.
pub fn start(ports: &[u16], token: String, handler: Handler) -> io::Result<u16> {
    let mut last_err = None;
    let mut bound = None;
    for &port in ports.iter().chain(&[0]) {
        match TcpListener::bind(("0.0.0.0", port)) {
            Ok(listener) => {
                bound = Some(listener);
                break;
            }
            Err(err) => last_err = Some(err),
        }
    }
    let Some(listener) = bound else {
        return Err(last_err.unwrap_or_else(|| io::ErrorKind::AddrInUse.into()));
    };
    let port = listener.local_addr()?.port();
    let token: Arc<str> = token.into();
    std::thread::spawn(move || {
        for conn in listener.incoming().flatten() {
            let handler = handler.clone();
            let token = token.clone();
            std::thread::spawn(move || {
                let _ = serve(conn, &token, &*handler);
            });
        }
    });
    Ok(port)
}

struct Request {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
}

impl Request {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

fn serve(mut stream: TcpStream, token: &str, handler: &dyn Fn(Incoming) -> Outcome) -> io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(30)))?;
    stream.set_write_timeout(Some(Duration::from_secs(30)))?;
    let remote = stream.peer_addr()?.ip();
    let local = stream.local_addr()?.ip();
    let mut reader = BufReader::new(stream.try_clone()?);
    let req = read_head(&mut reader)?;

    let (path, query) = req.path.split_once('?').unwrap_or((&req.path, ""));
    let sent_token = query_param(query, "t").or_else(|| req.header("x-token").map(str::to_owned));
    let allowed = remote.is_loopback()
        || (tailnet::is_tailscale(remote) && tailnet::is_tailscale(local))
        || sent_token.is_some_and(|t| constant_time_eq(t.as_bytes(), token.as_bytes()));

    match (req.method.as_str(), path) {
        // Reachability check you can open in Safari on the phone. Reveals nothing, so it's open.
        ("GET", "/") => respond(&mut stream, 200, "text/plain; charset=utf-8", b"ClipboardSync is running\n", "running"),
        ("POST", "/clip") if !allowed => reject(&mut stream, reader, 403, "wrong or missing token"),
        ("POST", "/clip") => {
            let body = match read_body(&mut reader, &mut stream, &req)? {
                Ok(body) => body,
                Err(code) => return reject(&mut stream, reader, code, "too large"),
            };
            match handle_clip(&req, body, handler) {
                Outcome::ToPc { image } => respond(&mut stream, 204, "", b"", if image { "to-pc image" } else { "to-pc text" }),
                Outcome::ToPhone { content_type, body, image } => {
                    respond(&mut stream, 200, content_type, &body, if image { "to-phone image" } else { "to-phone text" })
                }
                Outcome::NothingNew => respond(&mut stream, 204, "", b"", "nothing new"),
                Outcome::ClipboardBusy => respond(&mut stream, 503, "", b"", "clipboard busy"),
            }
        }
        _ => reject(&mut stream, reader, 404, "not found"),
    }
}

fn query_param(query: &str, key: &str) -> Option<String> {
    query.split('&').find_map(|pair| {
        let (k, v) = pair.split_once('=')?;
        (url_decode(k.as_bytes()) == key).then(|| url_decode(v.as_bytes()))
    })
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn handle_clip(req: &Request, body: Vec<u8>, handler: &dyn Fn(Incoming) -> Outcome) -> Outcome {
    let (text, file) = parse_payload(req, body);
    let text = text.filter(|t| !t.is_empty());
    let text_is_link = text.as_deref().is_some_and(is_single_url);
    // The image is ignored when the clipboard was a link: Shortcuts may "helpfully" download a
    // link to an image when turning it into a file, but you copied the link, not the picture.
    let image = file.filter(|f| !f.is_empty() && !text_is_link);
    handler(Incoming { text, image })
}

fn read_head(reader: &mut BufReader<TcpStream>) -> io::Result<Request> {
    let bad = || io::Error::new(io::ErrorKind::InvalidData, "bad request");
    let mut limited = reader.take(MAX_HEAD);
    let mut line = String::new();
    limited.read_line(&mut line)?;
    let mut parts = line.split_whitespace();
    let method = parts.next().ok_or_else(bad)?.to_owned();
    let path = parts.next().ok_or_else(bad)?.to_owned();

    let mut headers = Vec::new();
    loop {
        line.clear();
        if limited.read_line(&mut line)? == 0 {
            return Err(bad()); // connection closed or header limit hit
        }
        let l = line.trim_end_matches(['\r', '\n']);
        if l.is_empty() {
            break;
        }
        if let Some((k, v)) = l.split_once(':') {
            headers.push((k.trim().to_owned(), v.trim().to_owned()));
        }
    }
    Ok(Request { method, path, headers })
}

/// Ok(body), or Err(413) if it's over the size limit.
fn read_body(reader: &mut BufReader<TcpStream>, stream: &mut TcpStream, req: &Request) -> io::Result<Result<Vec<u8>, u16>> {
    if req.header("expect").is_some_and(|v| v.eq_ignore_ascii_case("100-continue")) {
        stream.write_all(b"HTTP/1.1 100 Continue\r\n\r\n")?;
    }

    if req.header("transfer-encoding").is_some_and(|v| v.to_ascii_lowercase().contains("chunked")) {
        let mut body = Vec::new();
        let mut line = String::new();
        loop {
            line.clear();
            reader.by_ref().take(1024).read_line(&mut line)?;
            let size_hex = line.trim().split(';').next().unwrap_or("");
            let size = usize::from_str_radix(size_hex, 16)
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "bad chunk"))?;
            if size == 0 {
                // Skip trailers up to the blank line.
                loop {
                    line.clear();
                    if reader.by_ref().take(8192).read_line(&mut line)? == 0 || line.trim().is_empty() {
                        break;
                    }
                }
                return Ok(Ok(body));
            }
            if body.len() + size > MAX_BODY {
                return Ok(Err(413));
            }
            let start = body.len();
            body.resize(start + size, 0);
            reader.read_exact(&mut body[start..])?;
            let mut crlf = [0u8; 2];
            reader.read_exact(&mut crlf)?;
        }
    }

    let len: usize = req.header("content-length").and_then(|v| v.parse().ok()).unwrap_or(0);
    if len > MAX_BODY {
        return Ok(Err(413));
    }
    let mut body = vec![0u8; len];
    reader.read_exact(&mut body)?;
    Ok(Ok(body))
}

fn parse_payload(req: &Request, body: Vec<u8>) -> (Option<String>, Option<Vec<u8>>) {
    let content_type = req.header("content-type").unwrap_or("");
    let lower = content_type.to_ascii_lowercase();

    if lower.starts_with("multipart/form-data") {
        let Some(boundary) = param(content_type, "boundary") else {
            return (None, None);
        };
        let parts = multipart(&body, &boundary);
        let text = parts
            .iter()
            .find(|p| p.name == "text")
            .map(|p| String::from_utf8_lossy(p.data).into_owned());
        let file = parts
            .iter()
            .find(|p| p.name == "file")
            .or_else(|| parts.iter().find(|p| p.has_filename))
            .map(|p| p.data.to_vec());
        return (text, file);
    }
    // A Shortcuts "Form" body with only text fields (no file field) is sent URL-encoded.
    if lower.starts_with("application/x-www-form-urlencoded") {
        let text = body
            .split(|&b| b == b'&')
            .filter_map(|pair| {
                let eq = pair.iter().position(|&b| b == b'=')?;
                (url_decode(&pair[..eq]) == "text").then(|| url_decode(&pair[eq + 1..]))
            })
            .next();
        return (text, None);
    }
    if lower.starts_with("image/") {
        return (None, Some(body));
    }
    if lower.contains("json") {
        if let Some(json::Value::Str(s)) = std::str::from_utf8(&body).ok().and_then(json::parse).as_ref().and_then(|v| v.get("text")) {
            return (Some(s.clone()), None);
        }
        // Not actually JSON with a "text" string: fall through and use it verbatim.
    }
    (Some(String::from_utf8_lossy(&body).into_owned()), None)
}

/// Decodes `application/x-www-form-urlencoded` (`+` is a space, `%XX` is a byte).
fn url_decode(s: &[u8]) -> String {
    let hex = |b: u8| (b as char).to_digit(16).map(|d| d as u8);
    let mut out = Vec::with_capacity(s.len());
    let mut i = 0;
    while i < s.len() {
        match s[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < s.len() => {
                match (hex(s[i + 1]), hex(s[i + 2])) {
                    (Some(h), Some(l)) => {
                        out.push(h << 4 | l);
                        i += 2;
                    }
                    _ => out.push(b'%'),
                }
            }
            b => out.push(b),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

struct Part<'a> {
    name: String,
    has_filename: bool,
    data: &'a [u8],
}

fn multipart<'a>(body: &'a [u8], boundary: &str) -> Vec<Part<'a>> {
    let delim = format!("--{boundary}").into_bytes();
    let end_delim = [b"\r\n".as_slice(), &delim].concat();
    let mut parts = Vec::new();
    let Some(mut pos) = find(body, &delim, 0) else {
        return parts;
    };
    loop {
        pos += delim.len();
        let rest = &body[pos.min(body.len())..];
        if rest.starts_with(b"--") || rest.is_empty() {
            break; // closing delimiter
        }
        if rest.starts_with(b"\r\n") {
            pos += 2;
        }
        let Some(head_end) = find(body, b"\r\n\r\n", pos) else { break };
        let headers = String::from_utf8_lossy(&body[pos..head_end]);
        let data_start = head_end + 4;
        let Some(data_end) = find(body, &end_delim, data_start) else { break };

        let disposition = headers
            .lines()
            .find_map(|l| l.split_once(':').filter(|(k, _)| k.trim().eq_ignore_ascii_case("content-disposition")))
            .map(|(_, v)| v.to_owned())
            .unwrap_or_default();
        parts.push(Part {
            name: param(&disposition, "name").unwrap_or_default(),
            has_filename: param(&disposition, "filename").is_some(),
            data: &body[data_start..data_end],
        });
        pos = data_end + 2;
    }
    parts
}

/// Reads `key=value` / `key="value"` from a header like `form-data; name="file"; filename="a.png"`.
fn param(header: &str, key: &str) -> Option<String> {
    header.split(';').skip(1).find_map(|p| {
        let (k, v) = p.split_once('=')?;
        k.trim().eq_ignore_ascii_case(key).then(|| v.trim().trim_matches('"').to_owned())
    })
}

fn find(haystack: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    if from > haystack.len() || needle.is_empty() {
        return None;
    }
    let first = needle[0];
    let mut i = from;
    while i + needle.len() <= haystack.len() {
        match haystack[i..haystack.len() - needle.len() + 1].iter().position(|&b| b == first) {
            None => return None,
            Some(off) => {
                i += off;
                if &haystack[i..i + needle.len()] == needle {
                    return Some(i);
                }
                i += 1;
            }
        }
    }
    None
}

fn is_single_url(s: &str) -> bool {
    let s = s.trim();
    let lower = s.to_ascii_lowercase();
    !s.contains(char::is_whitespace)
        && ((lower.starts_with("http://") && s.len() > 7) || (lower.starts_with("https://") && s.len() > 8))
}

fn respond(stream: &mut TcpStream, code: u16, content_type: &str, body: &[u8], result: &str) -> io::Result<()> {
    let reason = match code {
        200 => "OK",
        204 => "No Content",
        403 => "Forbidden",
        404 => "Not Found",
        413 => "Payload Too Large",
        503 => "Service Unavailable",
        _ => "Error",
    };
    let mut head = format!("HTTP/1.1 {code} {reason}\r\nX-Result: {result}\r\nContent-Length: {}\r\nConnection: close\r\n", body.len());
    if !content_type.is_empty() {
        head += &format!("Content-Type: {content_type}\r\n");
    }
    head += "\r\n";
    stream.write_all(head.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()
}

/// Responds with an empty body (see the module docs), then drains a bit of any unread request
/// body so the client sees the response instead of a connection reset.
fn reject(stream: &mut TcpStream, reader: BufReader<TcpStream>, code: u16, result: &str) -> io::Result<()> {
    respond(stream, code, "", b"", result)?;
    let _ = stream.shutdown(Shutdown::Write);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(1)));
    let _ = io::copy(&mut reader.take(1 << 20), &mut io::sink());
    Ok(())
}
