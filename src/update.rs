//! Keeps the installed copy up to date from GitHub Releases.
//!
//! Every release carries ClipboardSync.exe and latest.txt, which reads
//! "<version>\n<SHA-256 of the exe>\n". A minute after starting, and then every six hours (or
//! when you click "Check for updates" in the tray menu), the app reads latest.txt. If there's a
//! newer version it downloads that exe and checks its hash.
//!
//! Then it swaps the exe. A running exe can't be overwritten but it can be renamed, so this one
//! becomes ClipboardSync.exe.old and the download takes its name. The new copy is started with
//! `--updated-from <pid>`, waits for this one to exit, and deletes the .old file. The path stays
//! the same, so "Start with Windows" and the firewall rule keep working.
//!
//! Updates wait while the setup window is open, unless you asked for one.

use crate::install;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::Duration;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, WPARAM};
use windows::Win32::Networking::WinHttp::*;
use windows::Win32::Security::Cryptography::{BCryptHash, BCRYPT_SHA256_ALG_HANDLE};
use windows::Win32::System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, SendMessageW, WM_APP};

/// Where releases are published. Building with CLIPBOARDSYNC_RELEASES set (e.g. to a local
/// http:// server) points a test build elsewhere.
const RELEASES: &str = match option_env!("CLIPBOARDSYNC_RELEASES") {
    Some(url) => url,
    None => "https://github.com/MohsinCoding/clipboardsync/releases",
};
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Passed to the new copy, followed by the old copy's process id.
pub const UPDATED_FROM_ARG: &str = "--updated-from";

const FIRST_CHECK: Duration = Duration::from_secs(60);
const EVERY: Duration = Duration::from_secs(6 * 60 * 60);
/// How often to retry installing while the setup window is open.
const RETRY: Duration = Duration::from_secs(60);
/// The exe is about 0.5 MB; anything far bigger isn't ours.
const MAX_EXE: usize = 32 << 20;

/// Update thread → tray window: the result of a check you asked for. WPARAM: a `Status`.
pub const WM_UPDATE_STATUS: u32 = WM_APP + 6;
/// Update thread → tray window, sent (so it waits for the answer): "a new version is
/// downloaded, install it?" WPARAM: 1 if you asked. LPARAM: &Pending. Returns LATER,
/// INSTALLED or FAILED.
pub const WM_UPDATE_READY: u32 = WM_APP + 7;
pub const LATER: isize = 0;
pub const INSTALLED: isize = 1;
pub const FAILED: isize = 2;

pub enum Status {
    UpToDate,
    Failed,
}

impl From<usize> for Status {
    fn from(v: usize) -> Status {
        if v == 0 { Status::UpToDate } else { Status::Failed }
    }
}

/// A downloaded, verified exe waiting to be swapped in.
pub struct Pending {
    file: PathBuf,
}

enum Check {
    UpToDate,
    Failed,
    Ready(Pending),
}

/// Starts the update thread. Sending on the returned channel checks right away. With `auto`
/// off it only checks when asked.
pub fn spawn(tray: isize, auto: bool) -> Sender<()> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || run(tray, auto, rx));
    tx
}

fn run(tray: isize, auto: bool, rx: Receiver<()>) {
    let tray = HWND(tray as *mut _);
    let mut wait = FIRST_CHECK;
    loop {
        let mut asked = if auto {
            match rx.recv_timeout(wait) {
                Ok(()) => true,
                Err(RecvTimeoutError::Timeout) => false,
                Err(RecvTimeoutError::Disconnected) => return,
            }
        } else {
            match rx.recv() {
                Ok(()) => true,
                Err(_) => return,
            }
        };
        wait = EVERY;
        let pending = match check() {
            Check::Ready(pending) => pending,
            Check::UpToDate => {
                if asked {
                    status(tray, Status::UpToDate);
                }
                continue;
            }
            Check::Failed => {
                if asked {
                    status(tray, Status::Failed);
                }
                continue;
            }
        };
        loop {
            let answer = unsafe { SendMessageW(tray, WM_UPDATE_READY, Some(WPARAM(asked as usize)), Some(LPARAM(&pending as *const Pending as isize))) }.0;
            match answer {
                INSTALLED => return,
                LATER => match rx.recv_timeout(RETRY) {
                    Ok(()) => asked = true, // asked while waiting: install now
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => return,
                },
                _ => {
                    if asked {
                        status(tray, Status::Failed);
                    }
                    let _ = std::fs::remove_file(&pending.file);
                    break;
                }
            }
        }
    }
}

fn status(tray: HWND, status: Status) {
    let code = match status {
        Status::UpToDate => 0,
        Status::Failed => 1,
    };
    unsafe {
        let _ = PostMessageW(Some(tray), WM_UPDATE_STATUS, WPARAM(code), LPARAM(0));
    }
}

/// Reads latest.txt and, if it names a newer version, downloads and verifies that exe.
fn check() -> Check {
    let Some(latest) = get(&format!("{RELEASES}/latest/download/latest.txt"), 4096) else {
        return Check::Failed;
    };
    let latest = String::from_utf8_lossy(&latest);
    let mut lines = latest.lines().map(str::trim);
    let (Some(version), Some(hash)) = (lines.next(), lines.next()) else { return Check::Failed };
    let (Some(newest), Some(current)) = (parse_version(version), parse_version(VERSION)) else { return Check::Failed };
    if newest <= current {
        return Check::UpToDate;
    }

    let (major, minor, patch) = newest;
    let url = format!("{RELEASES}/download/v{major}.{minor}.{patch}/ClipboardSync.exe");
    let Some(exe) = get(&url, MAX_EXE) else { return Check::Failed };
    if !exe.starts_with(b"MZ") || !sha256_hex(&exe).eq_ignore_ascii_case(hash) {
        return Check::Failed;
    }
    let Some(file) = install::installed_exe().map(|p| p.with_file_name("ClipboardSync.exe.new")) else { return Check::Failed };
    match std::fs::write(&file, &exe) {
        Ok(()) => Check::Ready(Pending { file }),
        Err(_) => Check::Failed,
    }
}

/// "1.2.3" (or "v1.2.3") → (1, 2, 3).
fn parse_version(s: &str) -> Option<(u32, u32, u32)> {
    let mut parts = s.trim().trim_start_matches('v').split('.').map(|p| p.parse::<u32>().ok());
    let version = (parts.next()??, parts.next()??, parts.next()??);
    parts.next().is_none().then_some(version)
}

/// UI thread: swaps the downloaded exe in and starts it. True means it's running, and this copy
/// should quit now.
pub fn install(pending: &Pending) -> bool {
    let Some(exe) = install::installed_exe() else { return false };
    let old = exe.with_file_name("ClipboardSync.exe.old");
    let _ = std::fs::remove_file(&old);
    if std::fs::rename(&exe, &old).is_err() {
        return false;
    }
    if std::fs::rename(&pending.file, &exe).is_err() {
        let _ = std::fs::rename(&old, &exe);
        return false;
    }
    let pid = std::process::id().to_string();
    if std::process::Command::new(&exe).args([crate::STARTUP_ARG, UPDATED_FROM_ARG, &pid]).spawn().is_ok() {
        return true;
    }
    // Couldn't start it: put this version back.
    let _ = std::fs::rename(&exe, &pending.file);
    let _ = std::fs::rename(&old, &exe);
    false
}

/// In the new copy: wait (up to 10 s) for the old one to exit, so it has let go of the
/// single-instance lock, the port and the tray icon.
pub fn wait_for_exit(pid: u32) {
    unsafe {
        if let Ok(process) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
            WaitForSingleObject(process, 10_000);
            let _ = CloseHandle(process);
        }
    }
}

/// Deletes what an update leaves behind: the replaced exe, and any unused download.
pub fn cleanup() {
    if let Some(exe) = install::installed_exe() {
        for leftover in ["ClipboardSync.exe.old", "ClipboardSync.exe.new"] {
            let _ = std::fs::remove_file(exe.with_file_name(leftover));
        }
    }
}

fn sha256_hex(data: &[u8]) -> String {
    let mut digest = [0u8; 32];
    let status = unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, data, &mut digest) };
    if status.is_err() {
        return String::new();
    }
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// Closes a WinHTTP handle when dropped.
struct Internet(*mut core::ffi::c_void);

impl Drop for Internet {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = WinHttpCloseHandle(self.0);
            }
        }
    }
}

/// GET through the system proxy settings, following redirects (GitHub sends release downloads
/// on to its file servers). None unless it's a 200 of at most `limit` bytes.
fn get(url: &str, limit: usize) -> Option<Vec<u8>> {
    let (secure, rest) = match url.strip_prefix("https://") {
        Some(rest) => (true, rest),
        None => (false, url.strip_prefix("http://")?),
    };
    let (authority, path) = rest.split_at(rest.find('/')?);
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) => (host, port.parse().ok()?),
        None => (authority, if secure { 443 } else { 80 }),
    };
    unsafe {
        let agent = HSTRING::from(format!("ClipboardSync/{VERSION}"));
        let session = Internet(WinHttpOpen(&agent, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null(), PCWSTR::null(), 0));
        if session.0.is_null() {
            return None;
        }
        let _ = WinHttpSetTimeouts(session.0, 15_000, 15_000, 15_000, 60_000);
        let connection = Internet(WinHttpConnect(session.0, &HSTRING::from(host), port, 0));
        if connection.0.is_null() {
            return None;
        }
        let flags = if secure { WINHTTP_FLAG_SECURE | WINHTTP_FLAG_REFRESH } else { WINHTTP_FLAG_REFRESH };
        let request = Internet(WinHttpOpenRequest(connection.0, w!("GET"), &HSTRING::from(path), PCWSTR::null(), PCWSTR::null(), std::ptr::null(), flags));
        if request.0.is_null() {
            return None;
        }
        WinHttpSendRequest(request.0, None, None, 0, 0, 0).ok()?;
        WinHttpReceiveResponse(request.0, std::ptr::null_mut()).ok()?;

        let mut code = 0u32;
        let mut size = size_of::<u32>() as u32;
        let info = WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER;
        WinHttpQueryHeaders(request.0, info, PCWSTR::null(), Some(&mut code as *mut u32 as *mut _), &mut size, std::ptr::null_mut()).ok()?;
        if code != 200 {
            return None;
        }

        let mut body = Vec::new();
        let mut chunk = vec![0u8; 64 * 1024];
        loop {
            let mut read = 0u32;
            WinHttpReadData(request.0, chunk.as_mut_ptr().cast(), chunk.len() as u32, &mut read).ok()?;
            if read == 0 {
                return Some(body);
            }
            body.extend_from_slice(&chunk[..read as usize]);
            if body.len() > limit {
                return None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert_eq!(parse_version("1.2.3"), Some((1, 2, 3)));
        assert_eq!(parse_version("v0.10.0\r"), Some((0, 10, 0)));
        assert_eq!(parse_version("1.2"), None);
        assert_eq!(parse_version("1.2.3.4"), None);
        assert_eq!(parse_version("1.x.3"), None);
        assert!(parse_version("1.10.0") > parse_version("1.9.9"));
    }

    #[test]
    fn sha256() {
        assert_eq!(sha256_hex(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }
}
