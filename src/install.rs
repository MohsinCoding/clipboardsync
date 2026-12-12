//! "Installing" is just copying the exe to %LOCALAPPDATA%\ClipboardSync, so it keeps working
//! (and starting with Windows) even if the downloaded file is moved or deleted from Downloads.
//! Running a newer download replaces the installed copy. `--portable` skips all of this.

use crate::startup;
use std::path::{Path, PathBuf};
use std::time::Duration;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, LPARAM, WPARAM};
use windows::Win32::System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE};
use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, GetWindowThreadProcessId, PostMessageW};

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
    std::fs::create_dir_all(target.parent()?).ok()?;
    // The old copy may take a moment to release its file after exiting.
    let copied = (0..20).any(|_| {
        let ok = std::fs::copy(&current, &target).is_ok();
        if !ok {
            std::thread::sleep(Duration::from_millis(150));
        }
        ok
    });
    if !copied {
        return None;
    }

    // Start with Windows by default, unless you've turned it off in the tray menu before.
    if !startup::opted_out() {
        startup::set_for(&target, true);
    }

    std::process::Command::new(&target).spawn().ok()?;
    Some(())
}

/// Asks a running ClipboardSync to quit and waits (briefly) for it to exit.
fn stop_running_copy(tray_class: PCWSTR) {
    unsafe {
        let Ok(window) = FindWindowW(tray_class, PCWSTR::null()) else { return };
        let mut pid = 0u32;
        GetWindowThreadProcessId(window, Some(&mut pid));
        let process = OpenProcess(PROCESS_SYNCHRONIZE, false, pid).ok();
        let _ = PostMessageW(Some(window), WM_QUIT_FOR_UPDATE, WPARAM(0), LPARAM(0));
        if let Some(process) = process {
            WaitForSingleObject(process, 3000);
            let _ = CloseHandle(process);
        }
    }
}
