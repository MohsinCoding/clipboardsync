//! "Installing" is just copying the exe to %LOCALAPPDATA%\ClipboardSync, so it keeps working
//! (and starting with Windows) even if the downloaded file is moved or deleted from Downloads.
//! Opening a download while an older version is installed replaces it: the running copy is
//! closed (forced if it doesn't respond), its exe overwritten and any update leftovers removed.
//! Settings and the phone pairing in %APPDATA% are kept, so the phone doesn't need setting up
//! again. `--portable` skips all of this.

use crate::startup;
use std::path::{Path, PathBuf};
use std::time::Duration;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, LPARAM, WAIT_OBJECT_0, WPARAM};
use windows::Win32::System::Threading::{OpenProcess, TerminateProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE};
use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, GetWindowThreadProcessId, MessageBoxW, PostMessageW, MB_ICONWARNING, MB_OK};

pub const PORTABLE_ARG: &str = "--portable";

/// Posted to a running copy's tray window to make it quit (so its exe can be replaced).
pub const WM_QUIT_FOR_UPDATE: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 5;

pub fn installed_exe() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("ClipboardSync").join("ClipboardSync.exe"))
}

fn same_path(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf()).to_string_lossy().to_lowercase();
    norm(a) == norm(b)
}

/// Whether this process is the installed copy (the only one that updates itself).
pub fn is_installed_copy() -> bool {
    match (std::env::current_exe(), installed_exe()) {
        (Ok(current), Some(target)) => same_path(&current, &target),
        _ => false,
    }
}

/// If this exe isn't the installed copy: install it, start the installed copy, and return Some
/// (this process should exit). Returns None to keep running from here (already installed, or
/// installing failed, in which case running in place still works).
pub fn relocate(tray_class: PCWSTR) -> Option<()> {
    let current = std::env::current_exe().ok()?;
    let target = installed_exe()?;
    if same_path(&current, &target) {
        return None;
    }
    stop_running_copy(tray_class);
    // The old copy may take a moment to release its file after exiting.
    let copied = std::fs::create_dir_all(target.parent()?).is_ok()
        && (0..20).any(|_| {
            let ok = std::fs::copy(&current, &target).is_ok();
            if !ok {
                std::thread::sleep(Duration::from_millis(150));
            }
            ok
        });
    if !copied {
        // Still running the old version? Say so, rather than quietly leaving it in place (this
        // copy would only hand over to it). Otherwise run from here: it works, just uninstalled.
        if unsafe { FindWindowW(tray_class, PCWSTR::null()) }.is_ok() {
            unsafe {
                MessageBoxW(
                    None,
                    w!("ClipboardSync couldn't replace the version that's already installed.\n\nRight-click the ClipboardSync icon in the tray, click Quit, then open this file again."),
                    w!("ClipboardSync"),
                    MB_OK | MB_ICONWARNING,
                );
            }
            return Some(());
        }
        return None;
    }
    crate::update::cleanup();

    // Start with Windows by default, unless you've turned it off in the tray menu before.
    if !startup::opted_out() {
        startup::set_for(&target, true);
    }

    std::process::Command::new(&target).spawn().ok()?;
    Some(())
}

/// Asks a running ClipboardSync (any version) to quit, and ends it if it hasn't within 3 s.
fn stop_running_copy(tray_class: PCWSTR) {
    unsafe {
        let Ok(window) = FindWindowW(tray_class, PCWSTR::null()) else { return };
        let mut pid = 0u32;
        GetWindowThreadProcessId(window, Some(&mut pid));
        let process = OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_TERMINATE, false, pid)
            .or_else(|_| OpenProcess(PROCESS_SYNCHRONIZE, false, pid))
            .ok();
        let _ = PostMessageW(Some(window), WM_QUIT_FOR_UPDATE, WPARAM(0), LPARAM(0));
        if let Some(process) = process {
            if WaitForSingleObject(process, 3000) != WAIT_OBJECT_0 && TerminateProcess(process, 1).is_ok() {
                WaitForSingleObject(process, 2000);
            }
            let _ = CloseHandle(process);
        }
    }
}
