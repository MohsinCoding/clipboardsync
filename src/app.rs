//! Process lifetime: single instance, tray icon + menu, and the bridge from the HTTP server
//! threads to the UI thread (the clipboard must be written by a window-owning thread).

use crate::clipboard::{self, Payload, PcContent};
use crate::config::Config;
use crate::server::{self, Handler, Incoming, Outcome};
use crate::sync::{self, Direction};
use crate::{icon, imaging, install, setup, startup, update};
use std::cell::Cell;
use std::sync::atomic::{AtomicU16, AtomicU32, Ordering::Relaxed};
use std::sync::mpsc::Sender;
use std::sync::{Arc, OnceLock};
use windows::core::{w, HSTRING, PCSTR, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::System::DataExchange::AddClipboardFormatListener;
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Threading::{CreateMutexW, GetCurrentProcessId};
use windows::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const TRAY_CLASS: PCWSTR = w!("ClipboardSync.Tray");
const WM_TRAY: u32 = WM_APP + 1;
const WM_SHOW_SETUP: u32 = WM_APP + 2;
const WM_SET_CLIP: u32 = WM_APP + 3;
const WM_SYNC: u32 = WM_APP + 4;
const WM_CLIPBOARDUPDATE: u32 = 0x031D;

/// Server thread → UI thread: "the phone has this; which way should we go?"
struct SyncCall {
    phone_hash: Option<u64>,
    answer: SyncAnswer,
}

enum SyncAnswer {
    PhoneWins,
    SendToPhone(PcContent),
    Nothing,
}

/// Server thread → UI thread: "put this on the PC clipboard".
struct SetClip {
    payload: Payload,
    hash: u64,
}

const ID_SETUP: usize = 1;
const ID_STARTUP: usize = 2;
const ID_QUIT: usize = 3;
const ID_VERSION: usize = 4;
const ID_UPDATE: usize = 5;

static CONFIG: OnceLock<Config> = OnceLock::new();
static TOKEN: OnceLock<String> = OnceLock::new();
/// The port the server is listening on (0 = it couldn't start).
static PORT: AtomicU16 = AtomicU16::new(0);
/// The port the phone was last set up with (0 = unknown).
static SAVED_PORT: AtomicU16 = AtomicU16::new(0);
static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);
/// Wakes the update thread for "Check for updates" (only set for the installed copy).
static UPDATES: OnceLock<Sender<()>> = OnceLock::new();

thread_local! {
    static TRAY_ICON: Cell<isize> = const { Cell::new(0) };
}

pub fn config() -> &'static Config {
    CONFIG.get_or_init(Config::load)
}

/// The pairing token uploads over the local network must carry.
pub fn token() -> &'static str {
    TOKEN.get_or_init(crate::secret::load_or_create)
}

pub fn server_ok() -> bool {
    port() != 0
}

/// The port the server is listening on (0 if it couldn't start).
pub fn port() -> u16 {
    PORT.load(Relaxed)
}

/// The server had to move off the port the phone was set up with, so the phone needs to scan
/// step 2 again. Clears itself when the phone reaches the new port.
pub fn port_moved() -> bool {
    let saved = SAVED_PORT.load(Relaxed);
    saved != 0 && port() != 0 && saved != port()
}

/// The phone just reached us: from now on this is the port it knows.
fn confirm_port() {
    let port = port();
    if port != 0 && SAVED_PORT.swap(port, Relaxed) != port {
        Config::save_port(port);
    }
}

pub fn run(launched_at_login: bool, portable: bool, updated: bool) -> i32 {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);

        // Run from Downloads (or anywhere else)? Install to %LOCALAPPDATA% and hand over to that copy.
        if !launched_at_login && !portable && install::relocate(TRAY_CLASS).is_some() {
            return 0;
        }

        // One instance. Launching again just brings up the setup window in the running one.
        let _mutex = CreateMutexW(None, true, w!("Local\\ClipboardSync.SingleInstance"));
        if GetLastError() == ERROR_ALREADY_EXISTS {
            if !launched_at_login {
                signal_running_instance();
            }
            return 0;
        }

        allow_dark_menus();
        let cfg = config();
        let hinstance: HINSTANCE = GetModuleHandleW(None).map(Into::into).unwrap_or_default();

        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(tray_proc),
            hInstance: hinstance,
            lpszClassName: TRAY_CLASS,
            ..Default::default()
        };
        RegisterClassExW(&wc);
        // Hidden window: receives tray clicks and owns the clipboard. Never shown.
        let Ok(hwnd) = CreateWindowExW(WS_EX_TOOLWINDOW, TRAY_CLASS, w!("ClipboardSync"), WS_POPUP, 0, 0, 0, 0, None, None, Some(hinstance), None) else {
            return 1;
        };

        // Watch for copies on the PC, so a back-tap knows when the PC has something new.
        sync::init();
        let _ = AddClipboardFormatListener(hwnd);

        TRAY_ICON.set(icon::create(GetSystemMetrics(SM_CXSMICON)).0 as isize);
        TASKBAR_CREATED.store(RegisterWindowMessageW(w!("TaskbarCreated")), Relaxed);
        tray_add(hwnd);
        if updated {
            balloon(hwnd, "ClipboardSync updated", &format!("You're now on version {}.", update::VERSION));
        }

        // Only the installed copy updates itself (not a --portable or dev run).
        if !portable && install::is_installed_copy() {
            update::cleanup();
            let _ = UPDATES.set(update::spawn(hwnd.0 as isize, cfg.auto_update));
        }

        // Keep the login entry pointing at this exe. (Not for --portable runs, so a dev build
        // doesn't hijack the installed copy's entry.)
        if startup::is_enabled() && !portable {
            if let Ok(exe) = std::env::current_exe() {
                startup::set_for(&exe, true);
            }
        }

        let tray = hwnd.0 as isize;
        let handler: Handler = Arc::new(move |incoming| sync_clipboards(tray, incoming));
        // If the usual port is taken, the server moves to the next free one.
        match server::start(&cfg.port_candidates(), token().to_owned(), handler) {
            Ok(port) => {
                PORT.store(port, Relaxed);
                match Config::saved_port() {
                    Some(saved) => SAVED_PORT.store(saved, Relaxed),
                    None => confirm_port(), // first run: this is the port the QR code will carry
                }
            }
            Err(_) if launched_at_login => {
                MessageBoxW(None, w!("ClipboardSync couldn't start its server. Try restarting your PC."), w!("ClipboardSync"), MB_OK | MB_ICONWARNING);
            }
            Err(_) => {} // the setup window shows it
        }

        if port_moved() {
            // The phone still has the old port: open straight to the QR code it needs to rescan.
            setup::show_connect();
        } else if !launched_at_login {
            setup::show();
        }

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        0
    }
}

/// Runs on a server thread for each back-tap. The decision and clipboard access happen on the
/// UI thread (via SendMessage, which waits); heavy image decoding stays here.
fn sync_clipboards(tray: isize, incoming: Incoming) -> Outcome {
    confirm_port();
    let tray = HWND(tray as *mut _);
    let phone_hash = match (&incoming.image, &incoming.text) {
        (Some(bytes), _) => Some(sync::hash_bytes(bytes)),
        (None, Some(text)) => Some(sync::hash_text(text)),
        (None, None) => None,
    };

    let mut call = SyncCall { phone_hash, answer: SyncAnswer::Nothing };
    unsafe { SendMessageW(tray, WM_SYNC, None, Some(LPARAM(&mut call as *mut SyncCall as isize))) };
    match call.answer {
        SyncAnswer::SendToPhone(PcContent::Text(text)) => {
            Outcome::ToPhone { content_type: "text/plain; charset=utf-8", body: text.into_bytes(), image: false }
        }
        SyncAnswer::SendToPhone(PcContent::Png(png)) => Outcome::ToPhone { content_type: "image/png", body: png, image: true },
        SyncAnswer::Nothing => Outcome::NothingNew,
        SyncAnswer::PhoneWins => phone_to_pc(tray, incoming),
    }
}

fn phone_to_pc(tray: HWND, incoming: Incoming) -> Outcome {
    // The image if Windows can decode it, else the text (e.g. an unusual file type).
    let decoded = incoming.image.as_deref().and_then(|bytes| Some((imaging::decode(bytes)?, sync::hash_bytes(bytes))));
    let set = match (decoded, incoming.text) {
        (Some((image, hash)), _) => SetClip { payload: Payload::Image(image), hash },
        (None, Some(text)) => SetClip { hash: sync::hash_text(&text), payload: Payload::Text(clipboard::to_crlf(&text)) },
        (None, None) => return Outcome::NothingNew,
    };
    let ok = unsafe { SendMessageW(tray, WM_SET_CLIP, None, Some(LPARAM(&set as *const SetClip as isize))) }.0 == 1;
    match ok {
        true => Outcome::ToPc { image: matches!(set.payload, Payload::Image(_)) },
        false => Outcome::ClipboardBusy,
    }
}

/// UI thread: pick a direction, and if the PC is sending, read its clipboard.
unsafe fn answer_sync(hwnd: HWND, phone_hash: Option<u64>) -> SyncAnswer {
    let phone_new = match sync::decide(phone_hash) {
        Direction::PhoneToPc => return SyncAnswer::PhoneWins,
        Direction::Nothing => return SyncAnswer::Nothing,
        Direction::PcToPhone { phone_new } => phone_new,
    };
    match clipboard::read(hwnd) {
        Some(content) => {
            sync::synced(content.hash());
            let image = matches!(content, PcContent::Png(_));
            let kind = if image { "image" } else { "text" };
            set_tip(hwnd, &format!("ClipboardSync · sent {kind} to iPhone at {}", clock()));
            setup::notify_synced(image, true);
            SyncAnswer::SendToPhone(content)
        }
        // The PC clipboard holds something we can't send (e.g. files).
        None if phone_new => SyncAnswer::PhoneWins,
        None => SyncAnswer::Nothing,
    }
}

unsafe extern "system" fn tray_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_TRAY => {
            match (lparam.0 & 0xFFFF) as u32 {
                WM_LBUTTONUP => setup::show(),
                WM_RBUTTONUP | WM_CONTEXTMENU => show_menu(hwnd),
                _ => {}
            }
            LRESULT(0)
        }
        WM_SHOW_SETUP => {
            setup::show();
            LRESULT(0)
        }
        WM_SYNC => {
            let call = &mut *(lparam.0 as *mut SyncCall);
            call.answer = answer_sync(hwnd, call.phone_hash);
            LRESULT(0)
        }
        WM_SET_CLIP => {
            let set = &*(lparam.0 as *const SetClip);
            let ok = clipboard::set(hwnd, &set.payload);
            if ok {
                sync::synced(set.hash);
                let image = matches!(set.payload, Payload::Image(_));
                let kind = if image { "image" } else { "text" };
                set_tip(hwnd, &format!("ClipboardSync · got {kind} from iPhone at {}", clock()));
                setup::notify_synced(image, false);
            }
            LRESULT(ok as isize)
        }
        WM_CLIPBOARDUPDATE => {
            sync::pc_clipboard_changed();
            LRESULT(0)
        }
        update::WM_UPDATE_STATUS => {
            match update::Status::from(wparam.0) {
                update::Status::UpToDate => balloon(hwnd, "You're up to date", &format!("ClipboardSync {} is the newest version.", update::VERSION)),
                update::Status::Failed => balloon(hwnd, "Couldn't update ClipboardSync", "Check your internet connection and try again later."),
            }
            LRESULT(0)
        }
        update::WM_UPDATE_READY => {
            // A new version is downloaded. Wait while the setup window is open (unless you asked).
            let asked = wparam.0 == 1;
            if !asked && setup::is_open() {
                return LRESULT(update::LATER);
            }
            let pending = &*(lparam.0 as *const update::Pending);
            if !update::install(pending) {
                return LRESULT(update::FAILED);
            }
            // The new copy is starting; it waits for this one to exit.
            setup::close();
            let _ = DestroyWindow(hwnd);
            LRESULT(update::INSTALLED)
        }
        install::WM_QUIT_FOR_UPDATE => {
            // A newer download is replacing this exe.
            setup::close();
            let _ = DestroyWindow(hwnd);
            LRESULT(0)
        }
        WM_DESTROY => {
            tray_remove(hwnd);
            PostQuitMessage(0);
            LRESULT(0)
        }
        m if m != 0 && m == TASKBAR_CREATED.load(Relaxed) => {
            tray_add(hwnd); // Explorer restarted
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

unsafe fn show_menu(hwnd: HWND) {
    let Ok(menu) = CreatePopupMenu() else { return };
    let check = if startup::is_enabled() { MF_CHECKED } else { MF_UNCHECKED };
    let _ = AppendMenuW(menu, MF_STRING, ID_SETUP, w!("Set up iPhone…"));
    let _ = AppendMenuW(menu, MF_STRING | check, ID_STARTUP, w!("Start with Windows"));
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    let version = HSTRING::from(format!("ClipboardSync {}", update::VERSION));
    let _ = AppendMenuW(menu, MF_STRING | MF_GRAYED, ID_VERSION, &version);
    if UPDATES.get().is_some() {
        let _ = AppendMenuW(menu, MF_STRING, ID_UPDATE, w!("Check for updates"));
    }
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    let _ = AppendMenuW(menu, MF_STRING, ID_QUIT, w!("Quit ClipboardSync"));

    let mut pt = POINT::default();
    let _ = GetCursorPos(&mut pt);
    let _ = SetForegroundWindow(hwnd); // so the menu closes when clicking elsewhere
    let cmd = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY, pt.x, pt.y, None, hwnd, None).0 as usize;
    let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
    let _ = DestroyMenu(menu);

    match cmd {
        ID_SETUP => setup::show(),
        ID_STARTUP => startup::set_by_user(!startup::is_enabled()),
        ID_UPDATE => {
            if let Some(updates) = UPDATES.get() {
                let _ = updates.send(());
            }
        }
        ID_QUIT => {
            setup::close();
            let _ = DestroyWindow(hwnd);
        }
        _ => {}
    }
}

fn notify_data(hwnd: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        ..Default::default()
    }
}

fn copy_wide<const N: usize>(dst: &mut [u16; N], text: &str) {
    for (d, s) in dst.iter_mut().zip(text.encode_utf16().take(N - 1).chain(Some(0))) {
        *d = s;
    }
}

unsafe fn tray_add(hwnd: HWND) {
    let mut nid = notify_data(hwnd);
    nid.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
    nid.uCallbackMessage = WM_TRAY;
    nid.hIcon = HICON(TRAY_ICON.get() as *mut _);
    copy_wide(&mut nid.szTip, "ClipboardSync");
    let _ = Shell_NotifyIconW(NIM_ADD, &nid);
}

unsafe fn tray_remove(hwnd: HWND) {
    let _ = Shell_NotifyIconW(NIM_DELETE, &notify_data(hwnd));
}

unsafe fn set_tip(hwnd: HWND, text: &str) {
    let mut nid = notify_data(hwnd);
    nid.uFlags = NIF_TIP;
    copy_wide(&mut nid.szTip, text);
    let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
}

/// A Windows notification from the tray icon.
unsafe fn balloon(hwnd: HWND, title: &str, text: &str) {
    let mut nid = notify_data(hwnd);
    nid.uFlags = NIF_INFO;
    nid.dwInfoFlags = NIIF_NONE | NIIF_RESPECT_QUIET_TIME;
    copy_wide(&mut nid.szInfoTitle, title);
    copy_wide(&mut nid.szInfo, text);
    let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
}

fn clock() -> String {
    let t = unsafe { GetLocalTime() };
    let hour = match t.wHour % 12 {
        0 => 12,
        h => h,
    };
    format!("{hour}:{:02} {}", t.wMinute, if t.wHour < 12 { "AM" } else { "PM" })
}

unsafe fn signal_running_instance() {
    if let Ok(running) = FindWindowW(TRAY_CLASS, PCWSTR::null()) {
        let mut pid = 0u32;
        GetWindowThreadProcessId(running, Some(&mut pid));
        if pid != GetCurrentProcessId() {
            let _ = AllowSetForegroundWindow(pid); // let it bring its window to the front
        }
        let _ = PostMessageW(Some(running), WM_SHOW_SETUP, WPARAM(0), LPARAM(0));
    }
}

/// Dark tray menu when Windows is in dark mode. Uses uxtheme's (undocumented but stable since
/// Windows 10 1903) SetPreferredAppMode, as Explorer, Notepad++ and others do.
unsafe fn allow_dark_menus() {
    let Ok(uxtheme) = LoadLibraryW(w!("uxtheme.dll")) else { return };
    if let Some(set_preferred_app_mode) = GetProcAddress(uxtheme, PCSTR(135 as *const u8)) {
        let f: unsafe extern "system" fn(i32) -> i32 = std::mem::transmute(set_preferred_app_mode);
        f(1); // AllowDark: follow the system setting
    }
    if let Some(flush_menu_themes) = GetProcAddress(uxtheme, PCSTR(136 as *const u8)) {
        let f: unsafe extern "system" fn() = std::mem::transmute(flush_menu_themes);
        f();
    }
}
