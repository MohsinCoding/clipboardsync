//! "Start with Windows": a value under HKCU\…\Run. On by default (set when the app installs
//! itself); turning it off in the tray menu is remembered so updates don't turn it back on.

use crate::STARTUP_ARG;
use std::path::{Path, PathBuf};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Registry::*;

const RUN_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const VALUE_NAME: PCWSTR = w!("ClipboardSync");

pub fn is_enabled() -> bool {
    unsafe { RegGetValueW(HKEY_CURRENT_USER, RUN_KEY, VALUE_NAME, RRF_RT_REG_SZ, None, None, None) == ERROR_SUCCESS }
}

/// Marker file: you turned "Start with Windows" off, so installs/updates leave it off.
fn opt_out_marker() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|d| PathBuf::from(d).join("ClipboardSync").join("startup-off"))
}

pub fn opted_out() -> bool {
    opt_out_marker().is_some_and(|p| p.exists())
}

/// The tray menu toggle: also records your choice.
pub fn set_by_user(enabled: bool) {
    if let Some(marker) = opt_out_marker() {
        if enabled {
            let _ = std::fs::remove_file(marker);
        } else {
            if let Some(dir) = marker.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let _ = std::fs::write(marker, b"");
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        set_for(&exe, enabled);
    }
}

/// Points the login entry at `exe` (or removes it).
pub fn set_for(exe: &Path, enabled: bool) {
    unsafe {
        let mut key = HKEY::default();
        if RegCreateKeyExW(HKEY_CURRENT_USER, RUN_KEY, None, PCWSTR::null(), REG_OPTION_NON_VOLATILE, KEY_SET_VALUE, None, &mut key, None) != ERROR_SUCCESS {
            return;
        }
        if enabled {
            let command = format!("\"{}\" {STARTUP_ARG}", exe.display());
            let wide: Vec<u16> = command.encode_utf16().chain(Some(0)).collect();
            let bytes = std::slice::from_raw_parts(wide.as_ptr().cast::<u8>(), wide.len() * 2);
            let _ = RegSetValueExW(key, VALUE_NAME, None, REG_SZ, Some(bytes));
        } else {
            let _ = RegDeleteValueW(key, VALUE_NAME);
        }
        let _ = RegCloseKey(key);
    }
}
