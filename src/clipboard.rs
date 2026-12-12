//! Reads and writes the Windows clipboard. Must run on the UI thread (it owns `owner`).

use crate::imaging::{self, Decoded};
use std::time::Duration;
use windows::core::w;
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND};
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE};

const CF_DIB: u32 = 8;
const CF_UNICODETEXT: u32 = 13;
const CF_DIBV5: u32 = 17;

/// Something from the phone, to put on the PC clipboard.
pub enum Payload {
    Text(String),
    Image(Decoded),
}

/// The PC clipboard, ready to send to the phone.
pub enum PcContent {
    /// With LF line endings, as iOS expects.
    Text(String),
    Png(Vec<u8>),
}

impl PcContent {
    pub fn hash(&self) -> u64 {
        match self {
            PcContent::Text(t) => crate::sync::hash_text(t),
            PcContent::Png(b) => crate::sync::hash_bytes(b),
        }
    }
}

/// iOS uses LF; Windows apps expect CRLF.
pub fn to_crlf(s: &str) -> String {
    s.replace("\r\n", "\n").replace('\r', "\n").replace('\n', "\r\n")
}

/// Another app may briefly hold the clipboard open; retry for up to ~0.5s.
unsafe fn open(owner: HWND) -> bool {
    for _ in 0..20 {
        if OpenClipboard(Some(owner)).is_ok() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    false
}

pub fn set(owner: HWND, payload: &Payload) -> bool {
    unsafe {
        if !open(owner) {
            return false;
        }
        let _ = EmptyClipboard();
        let ok = match payload {
            Payload::Text(text) => {
                let wide: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
                put(CF_UNICODETEXT, std::slice::from_raw_parts(wide.as_ptr().cast(), wide.len() * 2))
            }
            Payload::Image(img) => {
                let ok = put(CF_DIB, &img.dib);
                if let Some(png) = &img.png {
                    let png_format = RegisterClipboardFormatW(w!("PNG"));
                    if png_format != 0 {
                        put(png_format, png);
                    }
                }
                ok
            }
        };
        let _ = CloseClipboard();
        ok
    }
}

unsafe fn put(format: u32, data: &[u8]) -> bool {
    let Ok(mem) = GlobalAlloc(GMEM_MOVEABLE, data.len()) else {
        return false;
    };
    let dst = GlobalLock(mem);
    if dst.is_null() {
        let _ = GlobalFree(Some(mem));
        return false;
    }
    std::ptr::copy_nonoverlapping(data.as_ptr(), dst.cast::<u8>(), data.len());
    let _ = GlobalUnlock(mem);
    if SetClipboardData(format, Some(HANDLE(mem.0))).is_err() {
        let _ = GlobalFree(Some(mem));
        return false;
    }
    true // the clipboard owns the memory now
}

enum Raw {
    Text(Vec<u8>),
    Png(Vec<u8>),
    Dib(Vec<u8>),
}

/// Reads the PC clipboard. Text wins over images, so e.g. copied spreadsheet cells (which Excel
/// also offers as a picture) arrive as text. Files and other formats aren't supported → None.
pub fn read(owner: HWND) -> Option<PcContent> {
    let raw = unsafe {
        if !open(owner) {
            return None;
        }
        let png_format = RegisterClipboardFormatW(w!("PNG"));
        let raw = [(CF_UNICODETEXT, 0u8), (png_format, 1), (CF_DIBV5, 2), (CF_DIB, 2)]
            .into_iter()
            .filter(|&(format, _)| format != 0 && IsClipboardFormatAvailable(format).is_ok())
            .find_map(|(format, kind)| {
                let bytes = get(format)?;
                Some(match kind {
                    0 => Raw::Text(bytes),
                    1 => Raw::Png(bytes),
                    _ => Raw::Dib(bytes),
                })
            });
        let _ = CloseClipboard(); // copy out first, convert after, so we don't hold the clipboard
        raw?
    };
    match raw {
        Raw::Text(bytes) => {
            let wide: Vec<u16> = bytes.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|&c| c != 0).collect();
            let text = String::from_utf16_lossy(&wide).replace("\r\n", "\n");
            (!text.trim().is_empty()).then_some(PcContent::Text(text))
        }
        Raw::Png(bytes) => Some(PcContent::Png(bytes)),
        Raw::Dib(bytes) => imaging::dib_to_png(&bytes).map(PcContent::Png),
    }
}

unsafe fn get(format: u32) -> Option<Vec<u8>> {
    let handle = GetClipboardData(format).ok()?;
    let mem = HGLOBAL(handle.0);
    let src = GlobalLock(mem);
    if src.is_null() {
        return None;
    }
    let bytes = std::slice::from_raw_parts(src.cast::<u8>(), GlobalSize(mem)).to_vec();
    let _ = GlobalUnlock(mem);
    Some(bytes)
}
