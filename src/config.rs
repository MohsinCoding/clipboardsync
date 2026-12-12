//! Optional settings in %APPDATA%\ClipboardSync\config.json. The app never writes this file;
//! everything has a built-in default, so it only exists if you want to override something.
//!
//! { "Port": 8765, "ShortcutUrl": "https://www.icloud.com/shortcuts/…", "ShortcutName": "ClipboardSync",
//!   "AutoUpdate": true }

use crate::json::{self, Value};
use std::path::PathBuf;

const DEFAULT_PORT: u16 = 8765;
const DEFAULT_SHORTCUT_URL: &str = "https://www.icloud.com/shortcuts/a75eb6a11b3b4a0083b250fddf2fe9cf";
const DEFAULT_SHORTCUT_NAME: &str = "ClipboardSync";

pub struct Config {
    /// The port to try first. If it's taken, the app moves to another one (see app.rs).
    pub port: u16,
    /// Whether config.json sets "Port" (then it wins over the remembered port).
    pub port_set: bool,
    /// iCloud link that installs the iPhone shortcut (QR code on page 1). Empty hides it.
    pub shortcut_url: String,
    /// The shortcut's name on the phone; the "connect" QR code runs it by name.
    pub shortcut_name: String,
    /// Check for and install new versions by itself. Off: only "Check for updates" does.
    pub auto_update: bool,
}

impl Config {
    pub fn path() -> Option<PathBuf> {
        std::env::var_os("APPDATA").map(|d| PathBuf::from(d).join("ClipboardSync").join("config.json"))
    }

    pub fn load() -> Config {
        let mut cfg = Config {
            port: DEFAULT_PORT,
            port_set: false,
            shortcut_url: DEFAULT_SHORTCUT_URL.to_owned(),
            shortcut_name: DEFAULT_SHORTCUT_NAME.to_owned(),
            auto_update: true,
        };
        let Some(root) = Self::path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|text| json::parse(&text))
        else {
            return cfg;
        };
        if let Some(Value::Num(n)) = root.get("Port") {
            if (1.0..=65535.0).contains(n) {
                cfg.port = *n as u16;
                cfg.port_set = true;
            }
        }
        if let Some(Value::Str(s)) = root.get("ShortcutUrl") {
            cfg.shortcut_url = s.trim().to_owned();
        }
        if let Some(Value::Str(s)) = root.get("ShortcutName") {
            if !s.trim().is_empty() {
                cfg.shortcut_name = s.trim().to_owned();
            }
        }
        if let Some(Value::Bool(on)) = root.get("AutoUpdate") {
            cfg.auto_update = *on;
        }
        cfg
    }

    /// The port the phone was last set up with, kept in %APPDATA%\ClipboardSync\port.
    pub fn saved_port() -> Option<u16> {
        let path = Self::path()?.with_file_name("port");
        std::fs::read_to_string(path).ok()?.trim().parse().ok().filter(|&p| p != 0)
    }

    pub fn save_port(port: u16) {
        if let Some(path) = Self::path().map(|p| p.with_file_name("port")) {
            if let Some(dir) = path.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let _ = std::fs::write(path, port.to_string());
        }
    }

    /// Ports to try, best first: the one the phone already knows, then the usual one and its
    /// neighbours. (The server falls back to any free port after these.)
    pub fn port_candidates(&self) -> Vec<u16> {
        let mut ports = Vec::new();
        let saved = Self::saved_port();
        if !self.port_set {
            ports.extend(saved);
        }
        ports.extend((0..20).filter_map(|i| self.port.checked_add(i)));
        if self.port_set {
            ports.extend(saved);
        }
        let mut unique = Vec::new();
        for p in ports {
            if !unique.contains(&p) {
                unique.push(p);
            }
        }
        unique
    }

    /// Runs the shortcut with `payload` as its input; the shortcut saves it for every later run.
    pub fn connect_url(&self, payload: &str) -> String {
        format!(
            "shortcuts://run-shortcut?name={}&input=text&text={}",
            percent_encode(&self.shortcut_name, b""),
            // These are legal unescaped in a query value; leaving them keeps the QR code small.
            percent_encode(payload, b":/?=;@,")
        )
    }
}

fn percent_encode(s: &str, keep: &[u8]) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) || keep.contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}
