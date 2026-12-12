//! The setup window: a three-step, dark, Linear-style wizard drawn with Direct2D + DirectWrite
//! (both built into Windows, so it costs nothing in binary size).
//!
//!   Step 1  QR → iCloud link that installs the shortcut.
//!   Step 2  Pick a trigger (double/triple Back Tap or the Action button), then a QR code →
//!           shortcuts://run-shortcut?…&text=<this PC's addresses>, which the shortcut saves.
//!           Beside it, a phone acting out the trigger; below, a tiny Settings screen showing
//!           what to pick once the shortcut opens Settings (see howto.rs).
//!   Step 3  "Try it out": a looping, code-drawn animation of copy → back-tap → paste, plus a
//!           live indicator that lights up when your first real clip arrives.

mod demo;
mod howto;

use crate::trigger::Trigger;
use crate::{app, firewall, icon, net};
use std::net::Ipv4Addr;
use std::cell::Cell;
use std::time::Instant;
use windows::core::{w, Result, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use std::mem::ManuallyDrop;
use windows::core::Interface;
use windows_numerics::{Matrix3x2, Vector2};

const CLASS: PCWSTR = w!("ClipboardSync.Setup");

// Layout, in DIPs.
const W: f32 = 420.0;
const H: f32 = 640.0;
const PAD: f32 = 32.0;
const FOOTER: f32 = 64.0;
const PANEL: f32 = 260.0;
/// Step 2's QR panel, which shares its row with the trigger animation.
const QR_PANEL: f32 = 240.0;

const ANIM_MS: f32 = 300.0;
const SLIDE: f32 = 28.0;
const TIMER_ANIM: usize = 1;
const TIMER_IP: usize = 2;
const TIMER_SCENE: usize = 3;

const PAGES: usize = 3;
const TRY_PAGE: usize = 2;

const WM_MOUSELEAVE: u32 = 0x02A3;
/// Posted by the app after a sync. wParam bit 0: it was an image; bit 1: it went PC → phone.
const WM_SYNCED: u32 = WM_APP + 10;
/// Posted when the firewall fix (admin prompt) finishes.
const WM_FIREWALL_RECHECK: u32 = WM_APP + 11;
/// Go to the page in wParam.
const WM_GO_PAGE: u32 = WM_APP + 12;
const CONNECT_PAGE: usize = 1;

const STYLE: WINDOW_STYLE = WINDOW_STYLE(WS_OVERLAPPED.0 | WS_CAPTION.0 | WS_SYSMENU.0);

/// Linear-ish dark palette.
mod pal {
    pub const BG: u32 = 0x0E0F11;
    pub const SURFACE: u32 = 0x16171A;
    pub const BORDER: u32 = 0x24262A;
    pub const BORDER_STRONG: u32 = 0x33363C;
    pub const DIVIDER: u32 = 0x1C1D21;
    pub const TEXT: u32 = 0xEEEFF1;
    pub const TEXT2: u32 = 0x9A9EA7;
    pub const TEXT3: u32 = 0x62666F;
    pub const ACCENT: u32 = 0x5E6AD2;
    pub const ACCENT_HOVER: u32 = 0x6D79DE;
    pub const ACCENT_PRESS: u32 = 0x5560C4;
    pub const GHOST_HOVER: u32 = 0x1C1D21;
    pub const TRACK: u32 = 0x2A2C31;
    pub const GREEN: u32 = 0x4CB782;
    pub const AMBER: u32 = 0xF2C94C;
    pub const RED: u32 = 0xEB5757;
    pub const WHITE: u32 = 0xFFFFFF;
    pub const QR_INK: u32 = 0x0E0F11;
}

thread_local! {
    static WINDOW: Cell<isize> = const { Cell::new(0) };
    /// Text layouts by (text, format, width, centered). Laying out text is a big part of each
    /// frame, and the same strings come back every frame.
    static LAYOUTS: std::cell::RefCell<std::collections::HashMap<(String, usize, u32, bool), IDWriteTextLayout>> =
        std::cell::RefCell::new(std::collections::HashMap::new());
    /// QR codes rendered to bitmaps: (render target, DPI scale, code, size in pixels).
    static QR_BITMAPS: std::cell::RefCell<Vec<((usize, u32, u64, u32), ID2D1Bitmap)>> = const { std::cell::RefCell::new(Vec::new()) };
    /// Recently blurred text, so a resting blur costs one bitmap draw per frame.
    static BLURS: std::cell::RefCell<Vec<(BlurKey, ID2D1Bitmap, f32)>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// What a cached blur was made from: render target, text, colour, blur width (in 1/100 DIP).
#[derive(PartialEq)]
struct BlurKey {
    target: usize,
    text: String,
    rgb: u32,
    sigma: u32,
}

/// Shows the window, or brings the existing one to the front.
pub fn show() {
    unsafe {
        let existing = HWND(WINDOW.get() as *mut _);
        if !existing.is_invalid() && IsWindow(Some(existing)).as_bool() {
            let _ = ShowWindow(existing, SW_RESTORE);
            let _ = SetForegroundWindow(existing);
            return;
        }
        if let Some(hwnd) = create() {
            WINDOW.set(hwnd.0 as isize);
        }
    }
}

pub fn is_open() -> bool {
    let hwnd = HWND(WINDOW.get() as *mut _);
    !hwnd.is_invalid() && unsafe { IsWindow(Some(hwnd)).as_bool() }
}

/// Shows the window on the "Connect this PC" step (when the phone needs to rescan it).
pub fn show_connect() {
    show();
    let hwnd = HWND(WINDOW.get() as *mut _);
    if !hwnd.is_invalid() {
        unsafe {
            let _ = PostMessageW(Some(hwnd), WM_GO_PAGE, WPARAM(CONNECT_PAGE), LPARAM(0));
        }
    }
}

/// Lets the "Try it out" page know a real sync just happened.
pub fn notify_synced(image: bool, to_phone: bool) {
    let hwnd = HWND(WINDOW.get() as *mut _);
    if !hwnd.is_invalid() {
        unsafe {
            let bits = image as usize | (to_phone as usize) << 1;
            let _ = PostMessageW(Some(hwnd), WM_SYNCED, WPARAM(bits), LPARAM(0));
        }
    }
}

pub fn close() {
    let hwnd = HWND(WINDOW.get() as *mut _);
    if !hwnd.is_invalid() {
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Button {
    Next,
    Back,
    Done,
    FixFirewall,
    Trigger(Trigger),
    /// Hover-only: an address pill on step 2 (blurred until hovered).
    Address(u8),
}

impl Button {
    fn clickable(self) -> bool {
        !matches!(self, Button::Address(_))
    }
}

#[derive(Clone, Copy)]
struct Rect {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

impl Rect {
    fn inset(self, d: f32) -> Rect {
        Rect { x: self.x + d, y: self.y + d, w: self.w - 2.0 * d, h: self.h - 2.0 * d }
    }
    fn contains(self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
}

struct Qr {
    size: usize,
    dark: Vec<bool>,
    /// Identifies the code, for the bitmap cache.
    hash: u64,
}

impl Qr {
    fn new(text: &str) -> Option<Qr> {
        use std::hash::{Hash, Hasher};
        let code = qrcode::QrCode::with_error_correction_level(text.as_bytes(), qrcode::EcLevel::M).ok()?;
        let dark: Vec<bool> = code.to_colors().into_iter().map(|c| c == qrcode::Color::Dark).collect();
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        dark.hash(&mut hasher);
        Some(Qr { size: code.width(), dark, hash: hasher.finish() })
    }
}

struct Fonts {
    step: IDWriteTextFormat,
    title: IDWriteTextFormat,
    body: IDWriteTextFormat,
    small: IDWriteTextFormat,
    strong: IDWriteTextFormat,
    button: IDWriteTextFormat,
    tiny: IDWriteTextFormat,
    tiny_strong: IDWriteTextFormat,
    micro: IDWriteTextFormat,
    micro_strong: IDWriteTextFormat,
}

impl Fonts {
    unsafe fn new(dw: &IDWriteFactory) -> Result<Fonts> {
        let make = |family: PCWSTR, weight: DWRITE_FONT_WEIGHT, size: f32| {
            dw.CreateTextFormat(family, None, weight, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, w!("en-us"))
        };
        let text = w!("Segoe UI Variable Text");
        Ok(Fonts {
            step: make(text, DWRITE_FONT_WEIGHT_MEDIUM, 12.0)?,
            title: make(w!("Segoe UI Variable Display"), DWRITE_FONT_WEIGHT_SEMI_BOLD, 22.0)?,
            body: make(text, DWRITE_FONT_WEIGHT_NORMAL, 14.0)?,
            small: make(text, DWRITE_FONT_WEIGHT_NORMAL, 12.5)?,
            strong: make(text, DWRITE_FONT_WEIGHT_SEMI_BOLD, 13.0)?,
            button: make(text, DWRITE_FONT_WEIGHT_SEMI_BOLD, 13.0)?,
            tiny: make(text, DWRITE_FONT_WEIGHT_NORMAL, 10.5)?,
            tiny_strong: make(text, DWRITE_FONT_WEIGHT_SEMI_BOLD, 10.0)?,
            micro: make(text, DWRITE_FONT_WEIGHT_NORMAL, 8.5)?,
            micro_strong: make(text, DWRITE_FONT_WEIGHT_SEMI_BOLD, 8.5)?,
        })
    }
}

struct Setup {
    d2d: ID2D1Factory,
    dw: IDWriteFactory,
    target: Option<(ID2D1HwndRenderTarget, ID2D1SolidColorBrush)>,
    fonts: Fonts,
    page: usize,
    prev_page: usize,
    anim_start: Option<Instant>,
    hover: Option<Button>,
    pressed: Option<Button>,
    tracking_mouse: bool,
    buttons: Vec<(Button, Rect)>,
    shortcut_qr: Option<Qr>,
    addrs: net::Addresses,
    connect_qr: Option<Qr>,
    /// How the shortcut gets run on the phone (picked on step 2).
    trigger: Trigger,
    /// When the "Try it out" animation (re)started.
    scene_start: Instant,
    /// Last real sync while this window was open: (when, was it an image, did it go PC → phone).
    received: Option<(Instant, bool, bool)>,
    /// Whether Windows Firewall lets the phone in on the current networks.
    firewall_ok: bool,
    /// Whether the footer is showing the "new port" notice (cleared once the phone reaches it).
    port_moved: bool,
    /// Per address pill: whether it's revealed (hovered), and since when, to ease the blur.
    reveal: [(bool, Instant); 2],
    ticks: u32,
}

/// What the "Connect this PC" QR code hands the shortcut, which saves it:
///
///   <subnet prefix>;<Wi-Fi upload URL>;<Tailscale upload URL>;<Settings URL>
///   e.g. 192.168.1.;http://192.168.1.20:8765/clip?t=…;http://100.101.102.103:8765/clip?t=…;prefs:root=…
///
/// The Settings URL is the page for the chosen trigger (Back Tap or Action button), which the
/// shortcut opens right after saving. It's last so older shortcuts (which only read items 1–3)
/// keep working.
///
/// On each trigger the shortcut checks its own IP: if it starts with the prefix it uses the Wi-Fi
/// URL, otherwise the Tailscale one. (Shortcuts can't catch a failed request and retry, so it has
/// to choose up front.)
///
/// Tailscale wins whenever this PC has it: a tailnet IP never changes, but the Wi-Fi one can
/// (DHCP), which would leave the saved URL pointing at nothing. So the prefix becomes "none",
/// which no phone IP starts with, and both URLs are the Tailscale one. Only without Tailscale
/// does the shortcut get the real subnet prefix and the Wi-Fi URL.
fn connect_payload(addrs: &net::Addresses, trigger: Trigger) -> Option<String> {
    let port = app::port();
    if port == 0 {
        return None;
    }
    let url = |ip: Ipv4Addr| format!("http://{ip}:{port}/clip?t={}", app::token());
    let settings = trigger.settings_url();
    match (addrs.lan, addrs.tailscale) {
        (_, Some(ts)) => Some(format!("none;{};{};{settings}", url(ts), url(ts))),
        (Some(lan), None) => Some(format!("{};{};{};{settings}", lan.subnet_prefix(), url(lan.ip), url(lan.ip))),
        (None, None) => None,
    }
}

fn connect_qr(addrs: &net::Addresses, trigger: Trigger) -> Option<Qr> {
    connect_payload(addrs, trigger).and_then(|payload| Qr::new(&app::config().connect_url(&payload)))
}

unsafe fn create() -> Option<HWND> {
    let hinstance: HINSTANCE = GetModuleHandleW(None).ok()?.into();
    register_class(hinstance);

    let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None).ok()?;
    let dw: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).ok()?;
    let fonts = Fonts::new(&dw).ok()?;
    let cfg = app::config();
    let addrs = net::current();
    let trigger = Trigger::load();

    let state = Box::new(Setup {
        d2d,
        dw,
        target: None,
        fonts,
        page: 0,
        prev_page: 0,
        anim_start: None,
        hover: None,
        pressed: None,
        tracking_mouse: false,
        buttons: Vec::new(),
        shortcut_qr: (!cfg.shortcut_url.is_empty()).then(|| Qr::new(&cfg.shortcut_url)).flatten(),
        connect_qr: connect_qr(&addrs, trigger),
        addrs,
        trigger,
        scene_start: Instant::now(),
        received: None,
        firewall_ok: firewall::allows_phone(),
        port_moved: app::port_moved(),
        reveal: [(false, Instant::now() - std::time::Duration::from_secs(1)); 2],
        ticks: 0,
    });

    let hwnd = CreateWindowExW(
        WINDOW_EX_STYLE::default(),
        CLASS,
        w!("ClipboardSync"),
        STYLE,
        CW_USEDEFAULT,
        CW_USEDEFAULT,
        400,
        600,
        None,
        None,
        Some(hinstance),
        Some(Box::into_raw(state) as *const _),
    )
    .ok()?;

    style_title_bar(hwnd);
    place_on_cursor_monitor(hwnd);
    let _ = SetTimer(Some(hwnd), TIMER_IP, 2000, None);
    let _ = ShowWindow(hwnd, SW_SHOW);
    let _ = SetForegroundWindow(hwnd);
    Some(hwnd)
}

unsafe fn register_class(hinstance: HINSTANCE) {
    let k = GetDpiForSystem() as f32 / 96.0;
    let wc = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(wndproc),
        hInstance: hinstance,
        hIcon: icon::create((32.0 * k) as i32),
        hIconSm: icon::create((16.0 * k) as i32),
        hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
        lpszClassName: CLASS,
        ..Default::default()
    };
    RegisterClassExW(&wc); // fails harmlessly if already registered
}

/// Dark title bar that blends into the window, with Windows 11 rounded corners.
unsafe fn style_title_bar(hwnd: HWND) {
    let set = |attr: DWMWINDOWATTRIBUTE, value: u32| {
        let _ = DwmSetWindowAttribute(hwnd, attr, &value as *const u32 as *const _, 4);
    };
    let colorref = |rgb: u32| ((rgb & 0xFF) << 16) | (rgb & 0xFF00) | ((rgb >> 16) & 0xFF);
    set(DWMWA_USE_IMMERSIVE_DARK_MODE, 1);
    set(DWMWA_CAPTION_COLOR, colorref(pal::BG));
    set(DWMWA_BORDER_COLOR, colorref(pal::BORDER));
    set(DWMWA_TEXT_COLOR, colorref(pal::TEXT2));
    set(DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND.0 as u32);
}

fn window_size(dpi: u32) -> (i32, i32) {
    let k = dpi as f32 / 96.0;
    let mut r = RECT { left: 0, top: 0, right: (W * k).round() as i32, bottom: (H * k).round() as i32 };
    unsafe {
        let _ = AdjustWindowRectExForDpi(&mut r, STYLE, false, WINDOW_EX_STYLE::default(), dpi);
    }
    (r.right - r.left, r.bottom - r.top)
}

/// Centers the window on the monitor the mouse is on (where you just clicked the tray icon).
unsafe fn place_on_cursor_monitor(hwnd: HWND) {
    let mut pt = POINT::default();
    let _ = GetCursorPos(&mut pt);
    let monitor = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    let _ = GetMonitorInfoW(monitor, &mut info);
    let (mut dpi_x, mut dpi_y) = (96u32, 96u32);
    let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y);
    let (w, h) = window_size(dpi_x);
    let work = info.rcWork;
    let x = work.left + (work.right - work.left - w) / 2;
    let y = work.top + (work.bottom - work.top - h) / 2;
    let _ = SetWindowPos(hwnd, None, x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
}

fn lo_word(v: isize) -> i32 {
    (v & 0xFFFF) as i16 as i32
}
fn hi_word(v: isize) -> i32 {
    ((v >> 16) & 0xFFFF) as i16 as i32
}

unsafe fn mouse_dip(hwnd: HWND, lparam: LPARAM) -> (f32, f32) {
    let k = GetDpiForWindow(hwnd) as f32 / 96.0;
    (lo_word(lparam.0) as f32 / k, hi_word(lparam.0) as f32 / k)
}

unsafe fn invalidate(hwnd: HWND) {
    let _ = InvalidateRect(Some(hwnd), None, false);
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == WM_NCCREATE {
        let cs = &*(lparam.0 as *const CREATESTRUCTW);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Setup;
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    // Note: `state` is never used across calls that can re-enter this function
    // (SetWindowPos, DestroyWindow, …).
    match msg {
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            BeginPaint(hwnd, &mut ps);
            (*ptr).paint(hwnd);
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_SIZE => {
            if let Some((target, _)) = &(*ptr).target {
                let size = D2D_SIZE_U { width: lo_word(lparam.0) as u16 as u32, height: hi_word(lparam.0) as u16 as u32 };
                let _ = target.Resize(&size);
            }
            LRESULT(0)
        }
        WM_GETDPISCALEDSIZE => {
            // Tell Windows our exact size at the new DPI (instead of a scaled guess).
            let (w, h) = window_size(wparam.0 as u32);
            let size = &mut *(lparam.0 as *mut SIZE);
            size.cx = w;
            size.cy = h;
            LRESULT(1)
        }
        WM_DPICHANGED => {
            let r = *(lparam.0 as *const RECT);
            let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
            invalidate(hwnd);
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let state = &mut *ptr;
            let (x, y) = mouse_dip(hwnd, lparam);
            if !state.tracking_mouse {
                let mut track = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                state.tracking_mouse = TrackMouseEvent(&mut track).is_ok();
            }
            let hit = state.hit(x, y);
            if hit != state.hover {
                state.hover = hit;
                invalidate(hwnd);
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            let state = &mut *ptr;
            state.tracking_mouse = false;
            if state.hover.take().is_some() {
                invalidate(hwnd);
            }
            LRESULT(0)
        }
        WM_SETCURSOR => {
            if lo_word(lparam.0) as u32 == HTCLIENT && (*ptr).hover.is_some_and(Button::clickable) {
                SetCursor(LoadCursorW(None, IDC_HAND).ok());
                return LRESULT(1);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_LBUTTONDOWN => {
            let (x, y) = mouse_dip(hwnd, lparam);
            let pressed = (*ptr).hit(x, y);
            (*ptr).pressed = pressed;
            if pressed.is_some() {
                SetCapture(hwnd);
                invalidate(hwnd);
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let (x, y) = mouse_dip(hwnd, lparam);
            let pressed = (*ptr).pressed.take();
            let hit = (*ptr).hit(x, y);
            let _ = ReleaseCapture();
            invalidate(hwnd);
            if let Some(button) = pressed.filter(|b| Some(*b) == hit) {
                activate(hwnd, ptr, button);
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let page = (*ptr).page;
            let last = page == PAGES - 1;
            match VIRTUAL_KEY(wparam.0 as u16) {
                VK_RETURN | VK_RIGHT if !last => activate(hwnd, ptr, Button::Next),
                VK_RETURN if last => activate(hwnd, ptr, Button::Done),
                VK_LEFT | VK_BACK if page > 0 => activate(hwnd, ptr, Button::Back),
                VK_ESCAPE => {
                    let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_TIMER => {
            let state = &mut *ptr;
            match wparam.0 {
                TIMER_ANIM => {
                    if state.progress().is_none() {
                        let _ = KillTimer(Some(hwnd), TIMER_ANIM);
                        state.anim_start = None;
                    }
                    invalidate(hwnd);
                }
                TIMER_SCENE => invalidate(hwnd),
                TIMER_IP => {
                    // Tailscale may connect (or the IP change) while the window is open.
                    // The firewall check walks every rule, so only every ~10s (and after a fix).
                    state.ticks += 1;
                    if state.ticks % 5 == 0 {
                        let ok = firewall::allows_phone();
                        if ok != state.firewall_ok {
                            state.firewall_ok = ok;
                            invalidate(hwnd);
                        }
                    }
                    if app::port_moved() != state.port_moved {
                        state.port_moved = !state.port_moved;
                        invalidate(hwnd);
                    }
                    let addrs = net::current();
                    if addrs != state.addrs {
                        state.connect_qr = connect_qr(&addrs, state.trigger);
                        state.addrs = addrs;
                        invalidate(hwnd);
                    }
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_FIREWALL_RECHECK => {
            (*ptr).firewall_ok = firewall::allows_phone();
            invalidate(hwnd);
            LRESULT(0)
        }
        WM_GO_PAGE => {
            (*ptr).go(hwnd, wparam.0.min(PAGES - 1));
            LRESULT(0)
        }
        WM_SYNCED => {
            (*ptr).received = Some((Instant::now(), wparam.0 & 1 != 0, wparam.0 & 2 != 0));
            invalidate(hwnd);
            LRESULT(0)
        }
        WM_DESTROY => {
            let _ = KillTimer(Some(hwnd), TIMER_ANIM);
            let _ = KillTimer(Some(hwnd), TIMER_IP);
            let _ = KillTimer(Some(hwnd), TIMER_SCENE);
            WINDOW.set(0);
            BLURS.with_borrow_mut(Vec::clear); // these belong to this window's render target
            QR_BITMAPS.with_borrow_mut(Vec::clear);
            LAYOUTS.with_borrow_mut(|l| l.clear());
            howto::forget_hand();
            LRESULT(0)
        }
        WM_NCDESTROY => {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            drop(Box::from_raw(ptr));
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

unsafe fn activate(hwnd: HWND, ptr: *mut Setup, button: Button) {
    match button {
        Button::Next => {
            let page = ((*ptr).page + 1).min(PAGES - 1);
            (*ptr).go(hwnd, page);
        }
        Button::Back => {
            let page = (*ptr).page.saturating_sub(1);
            (*ptr).go(hwnd, page);
        }
        Button::Done => {
            let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
        Button::FixFirewall => firewall::fix(hwnd, WM_FIREWALL_RECHECK),
        Button::Trigger(trigger) => {
            let state = &mut *ptr;
            if state.trigger != trigger {
                state.trigger = trigger;
                trigger.save();
                state.connect_qr = connect_qr(&state.addrs, trigger);
                state.scene_start = Instant::now(); // replay the how-to from the top
                invalidate(hwnd);
            }
        }
        Button::Address(_) => {}
    }
}

fn ease_out_cubic(t: f32) -> f32 {
    1.0 - (1.0 - t).powi(3)
}

fn color(rgb: u32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: ((rgb >> 16) & 0xFF) as f32 / 255.0,
        g: ((rgb >> 8) & 0xFF) as f32 / 255.0,
        b: (rgb & 0xFF) as f32 / 255.0,
        a: 1.0,
    }
}

fn mix(a: u32, b: u32, t: f32) -> u32 {
    let ch = |shift: u32| {
        let (x, y) = (((a >> shift) & 0xFF) as f32, ((b >> shift) & 0xFF) as f32);
        ((x + (y - x) * t).round() as u32) << shift
    };
    ch(16) | ch(8) | ch(0)
}

impl Setup {
    fn hit(&self, x: f32, y: f32) -> Option<Button> {
        if self.anim_start.is_some() {
            return None;
        }
        self.buttons.iter().find(|(_, r)| r.contains(x, y)).map(|(b, _)| *b)
    }

    unsafe fn go(&mut self, hwnd: HWND, page: usize) {
        if page == self.page {
            return;
        }
        self.prev_page = self.page;
        self.page = page;
        self.anim_start = Some(Instant::now());
        self.hover = None;
        let _ = SetTimer(Some(hwnd), TIMER_ANIM, 10, None);
        // The animations only tick (at 30 fps) while their pages are showing.
        if page == TRY_PAGE || page == CONNECT_PAGE {
            self.scene_start = Instant::now();
            let _ = SetTimer(Some(hwnd), TIMER_SCENE, 33, None);
        } else {
            let _ = KillTimer(Some(hwnd), TIMER_SCENE);
        }
        invalidate(hwnd);
    }

    /// Linear 0→1 while a page transition is running.
    fn progress(&self) -> Option<f32> {
        let t = self.anim_start?.elapsed().as_secs_f32() * 1000.0 / ANIM_MS;
        (t < 1.0).then_some(t)
    }

    unsafe fn paint(&mut self, hwnd: HWND) {
        if self.target.is_none() {
            let mut rc = RECT::default();
            let _ = GetClientRect(hwnd, &mut rc);
            let props = D2D1_RENDER_TARGET_PROPERTIES {
                // Software rendering: a small static wizard doesn't need the GPU, and skipping it
                // avoids loading the graphics driver (~40 MB that would linger after closing).
                r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                ..Default::default()
            };
            let hwnd_props = D2D1_HWND_RENDER_TARGET_PROPERTIES {
                hwnd,
                pixelSize: D2D_SIZE_U { width: rc.right as u32, height: rc.bottom as u32 },
                presentOptions: D2D1_PRESENT_OPTIONS_NONE,
            };
            let Ok(target) = self.d2d.CreateHwndRenderTarget(&props, &hwnd_props) else { return };
            let Ok(brush) = target.CreateSolidColorBrush(&color(pal::TEXT), None) else { return };
            self.target = Some((target, brush));
        }
        let Some((target, brush)) = self.target.clone() else { return };

        let dpi = GetDpiForWindow(hwnd) as f32;
        target.SetDpi(dpi, dpi);
        target.BeginDraw();
        target.Clear(Some(&color(pal::BG)));

        let dw = self.dw.clone(); // COM AddRef; frees `self` for the &mut self draw calls
        self.buttons.clear(); // collected while drawing: the step 2 picker, then the footer
        let mut g = Gfx { rt: &target, brush: &brush, dw: &dw, k: dpi / 96.0, alpha: 1.0, dx: 0.0, dy: 0.0 };

        // Step indicator: each segment fills in as you reach its step.
        let anim = self.progress();
        let pos = match anim {
            Some(t) => self.prev_page as f32 + (self.page as f32 - self.prev_page as f32) * ease_out_cubic(t),
            None => self.page as f32,
        };
        for i in 0..PAGES {
            let fill = (pos - i as f32 + 1.0).clamp(0.0, 1.0);
            g.fill(Rect { x: PAD + 30.0 * i as f32, y: 30.0, w: 24.0, h: 3.0 }, 1.5, mix(pal::TRACK, pal::ACCENT, fill));
        }

        // Page content. Transition in two beats so the pages never overlap:
        // the old one fades out drifting away, then the new one fades in sliding into place.
        match anim {
            Some(t) => {
                const EXIT: f32 = 0.35;
                let dir = if self.page > self.prev_page { 1.0 } else { -1.0 };
                if t < EXIT {
                    let e = t / EXIT;
                    g.alpha = 1.0 - e;
                    g.dx = -0.4 * SLIDE * e * e * dir;
                    self.draw_page(&g, self.prev_page);
                } else {
                    let e = ease_out_cubic((t - EXIT) / (1.0 - EXIT));
                    g.alpha = e;
                    g.dx = SLIDE * (1.0 - e) * dir;
                    self.draw_page(&g, self.page);
                }
            }
            None => self.draw_page(&g, self.page),
        }
        g.alpha = 1.0;
        g.dx = 0.0;
        self.draw_footer(&g);

        if let Err(err) = target.EndDraw(None, None) {
            if err.code() == D2DERR_RECREATE_TARGET {
                self.target = None; // device lost; rebuilt on next paint
                invalidate(hwnd);
            }
        }
    }

    fn draw_page(&mut self, g: &Gfx, page: usize) {
        let f = &self.fonts;
        let content_w = W - 2.0 * PAD;

        g.text(&format!("Step {} of {PAGES}", page + 1), &f.step, PAD + 30.0 * PAGES as f32 + 6.0, 23.0, 200.0, pal::TEXT3, false);

        let try_body;
        let (title, body) = match page {
            0 => ("Add the shortcut", "Scan with your iPhone's Camera, then tap Add Shortcut."),
            1 => ("Connect this PC", "Pick a trigger, then scan with your iPhone."),
            _ => {
                try_body = format!("Copy on either device, then {}. It lands on the other one.", self.trigger.action());
                ("Try it out", try_body.as_str())
            }
        };
        g.text(title, &f.title, PAD, 50.0, content_w, pal::TEXT, false);
        let body_h = g.text(body, &f.body, PAD, 88.0, content_w, pal::TEXT2, false);
        let top = 88.0 + body_h + 22.0;

        if page == TRY_PAGE {
            self.draw_try(g, top);
            return;
        }
        if page == CONNECT_PAGE {
            self.draw_connect(g, top - 8.0, page == self.page);
            return;
        }

        let panel = Rect { x: (W - PANEL) / 2.0, y: top, w: PANEL, h: PANEL };
        let missing = ("No shortcut link set", "Add \"ShortcutUrl\" to %APPDATA%\\ClipboardSync\\config.json.");
        self.draw_qr(g, panel, 12.0, self.shortcut_qr.as_ref(), missing);
        let note = format!(
            "Have an older \u{201C}{0}\u{201D} shortcut? Delete it first, so step 2 can find this one.",
            app::config().shortcut_name
        );
        g.text(&note, &self.fonts.small, PAD + 8.0, panel.y + panel.h + 16.0, content_w - 16.0, pal::TEXT3, true);
    }

    /// QR panel: a dark surface holding a white card (QR codes need dark-on-light to scan).
    fn draw_qr(&self, g: &Gfx, panel: Rect, inset: f32, qr: Option<&Qr>, (head, sub): (&str, &str)) {
        let f = &self.fonts;
        g.fill(panel, 18.0, pal::SURFACE);
        g.stroke(panel, 18.0, pal::BORDER);
        match qr {
            Some(qr) => {
                let card = panel.inset(inset);
                g.fill(card, 12.0, pal::WHITE);
                g.qr(qr, card);
            }
            None => {
                let inner = panel.inset(24.0);
                g.dot(panel.x + panel.w / 2.0, inner.y + 70.0, 4.0, pal::AMBER);
                g.text(head, &f.strong, inner.x, inner.y + 88.0, inner.w, pal::TEXT, true);
                g.text(sub, &f.small, inner.x, inner.y + 112.0, inner.w, pal::TEXT2, true);
            }
        }
    }

    /// Step 2: the trigger picker; the QR code beside a phone acting out the trigger; the
    /// addresses being saved; then what to pick in Settings, with a tiny screen showing it.
    fn draw_connect(&mut self, g: &Gfx, top: f32, interactive: bool) {
        let content_w = W - 2.0 * PAD;
        let t = self.scene_start.elapsed().as_secs_f32();
        let mut y = self.draw_trigger_picker(g, top, interactive) + 12.0;

        let qr_panel = Rect { x: PAD, y, w: QR_PANEL, h: QR_PANEL };
        let missing = ("No network connection", "Connect this PC to Wi-Fi or Ethernet.");
        self.draw_qr(g, qr_panel, 10.0, self.connect_qr.as_ref(), missing);
        let stage = Rect { x: PAD + QR_PANEL + 10.0, y, w: content_w - QR_PANEL - 10.0, h: QR_PANEL };
        g.fill(stage, 18.0, pal::SURFACE);
        g.stroke(stage, 18.0, pal::BORDER);
        g.clipped(stage.inset(1.0), 17.0, || howto::trigger(g, &self.fonts, stage, t % howto::TRIGGER_LOOP, self.trigger));
        y += QR_PANEL + 10.0;

        y = self.draw_addresses(g, y, interactive) + 10.0;

        // Last step: the shortcut opens the Settings page for the chosen trigger, but choosing
        // the shortcut there can't be automated, so show how.
        let card = Rect { x: PAD, y, w: content_w, h: 108.0 };
        g.fill(card, 14.0, pal::SURFACE);
        g.stroke(card, 14.0, pal::BORDER);
        let screen = Rect { x: card.x + 10.0, y: card.y + 10.0, w: 108.0, h: card.h - 20.0 };
        let name = &app::config().shortcut_name;
        howto::settings(g, &self.fonts, screen, t % howto::SETTINGS_LOOP, self.trigger, name);
        let f = &self.fonts;
        let tx = screen.x + screen.w + 16.0;
        let tw = card.x + card.w - 14.0 - tx;
        let lead = "Then, on your iPhone";
        let line = self.trigger.instruction(name);
        let lead_h = g.measure_wrapped(lead, &f.small, tw);
        let line_h = g.measure_wrapped(&line, &f.strong, tw);
        let ty = card.y + (card.h - lead_h - 4.0 - line_h) / 2.0;
        g.text(lead, &f.small, tx, ty, tw, pal::TEXT3, false);
        g.text(&line, &f.strong, tx, ty + lead_h + 4.0, tw, pal::TEXT, false);
    }

    /// This PC's addresses, as two pills: Wi-Fi and Tailscale. The green dot marks the one the
    /// shortcut will use (Tailscale when it's on; see `connect_payload`). The addresses stay
    /// blurred unless hovered. Returns the bottom edge.
    fn draw_addresses(&mut self, g: &Gfx, y: f32, interactive: bool) -> f32 {
        let f = &self.fonts;
        let wifi = self.addrs.lan.map(|l| l.ip.to_string());
        let ts = self.addrs.tailscale.map(|ip| ip.to_string());
        let chips = [
            ("Wi-Fi", wifi.as_deref().unwrap_or("not connected"), wifi.is_some()),
            ("Tailscale", ts.as_deref().unwrap_or("off"), ts.is_some()),
        ];
        let used = [ts.is_none() && wifi.is_some(), ts.is_some()];
        let measured: Vec<_> = chips
            .iter()
            .map(|(label, value, _)| (g.measure(label, &f.small), g.measure(value, &f.strong)))
            .collect();
        let widths: Vec<f32> = measured.iter().map(|((lw, _), (vw, _))| 12.0 + 6.0 + 7.0 + lw + 6.0 + vw + 12.0).collect();
        let mut x = (W - widths.iter().sum::<f32>() - 8.0) / 2.0;
        for (i, (((label, value, on), ((lw, lh), (vw, vh))), w)) in chips.iter().zip(&measured).zip(&widths).enumerate() {
            let chip = Rect { x, y, w: *w, h: 30.0 };
            let button = Button::Address(i as u8);
            // Hovering eases the blur away (and back when the mouse leaves).
            let hovered = self.hover == Some(button);
            let (was, since) = &mut self.reveal[i];
            if *was != hovered {
                *was = hovered;
                *since = Instant::now();
            }
            let eased = ease_out_cubic(demo::ramp(since.elapsed().as_secs_f32(), 0.0, 0.22));
            let clear = if !*on { 1.0 } else if hovered { eased } else { 1.0 - eased };
            g.fill(chip, 15.0, pal::SURFACE);
            g.stroke(chip, 15.0, mix(pal::BORDER, pal::BORDER_STRONG, if *on { clear } else { 0.0 }));
            g.dot(chip.x + 15.0, chip.y + 15.0, 3.0, if used[i] { pal::GREEN } else { pal::TEXT3 });
            let lx = chip.x + 12.0 + 6.0 + 7.0;
            g.text(label, &f.small, lx, chip.y + (30.0 - lh) / 2.0, lw + 2.0, pal::TEXT3, false);
            let (vx, vy) = (lx + lw + 6.0, chip.y + (30.0 - vh) / 2.0);
            if *on {
                g.blurred_text(value, &f.strong, vx, vy, vw + 2.0, mix(pal::TEXT2, pal::TEXT, clear), 3.2 * (1.0 - clear));
            } else {
                g.text(value, &f.strong, vx, vy, vw + 2.0, pal::TEXT3, false);
            }
            if interactive && *on {
                self.buttons.push((button, chip));
            }
            x += w + 8.0;
        }
        y + 30.0
    }

    /// Segmented control for how the shortcut gets run. Returns its bottom edge.
    fn draw_trigger_picker(&mut self, g: &Gfx, y: f32, interactive: bool) -> f32 {
        let f = &self.fonts;
        let bar = Rect { x: PAD, y, w: W - 2.0 * PAD, h: 34.0 };
        g.fill(bar, 9.0, pal::SURFACE);
        g.stroke(bar, 9.0, pal::BORDER);
        let seg_w = (bar.w - 6.0) / Trigger::ALL.len() as f32;
        for (i, trigger) in Trigger::ALL.into_iter().enumerate() {
            let seg = Rect { x: bar.x + 3.0 + seg_w * i as f32, y: bar.y + 3.0, w: seg_w, h: bar.h - 6.0 };
            let selected = trigger == self.trigger;
            let hovered = self.hover == Some(Button::Trigger(trigger));
            if selected {
                g.fill(seg, 6.5, pal::TRACK);
                g.stroke(seg, 6.5, pal::BORDER_STRONG);
            } else if hovered {
                g.fill(seg, 6.5, pal::GHOST_HOVER);
            }
            let label = trigger.label();
            let (_, th) = g.measure(label, &f.button);
            let ink = if selected || hovered { pal::TEXT } else { pal::TEXT2 };
            g.text(label, &f.button, seg.x, seg.y + (seg.h - th) / 2.0, seg.w, ink, true);
            if interactive {
                self.buttons.push((Button::Trigger(trigger), seg));
            }
        }
        bar.y + bar.h
    }

    /// Step 3: the demo animation, then a live status chip for the user's own first try.
    fn draw_try(&self, g: &Gfx, top: f32) {
        let f = &self.fonts;
        let panel = Rect { x: PAD, y: top, w: W - 2.0 * PAD, h: 290.0 };
        g.fill(panel, 18.0, pal::SURFACE);
        g.stroke(panel, 18.0, pal::BORDER);
        let elapsed = self.scene_start.elapsed().as_secs_f32();
        demo::draw(g, f, panel, elapsed % demo::LOOP, self.trigger);

        let pulse = 0.5 + 0.5 * (elapsed * std::f32::consts::TAU * 0.8).sin();
        let (dot, dot_alpha, msg) = match self.received {
            Some((_, true, false)) => (pal::GREEN, 1.0, "Got it! Your image is on this PC's clipboard."),
            Some((_, false, false)) => (pal::GREEN, 1.0, "Got it! Your text is on this PC's clipboard."),
            Some((_, true, true)) => (pal::GREEN, 1.0, "Sent this PC's image to your iPhone."),
            Some((_, false, true)) => (pal::GREEN, 1.0, "Sent this PC's text to your iPhone."),
            None => (pal::AMBER, 0.35 + 0.65 * pulse, "Waiting for your first try\u{2026}"),
        };
        let (tw, th) = g.measure(msg, &f.small);
        let w = tw + 14.0 + 6.0 + 8.0 + 14.0;
        let chip = Rect { x: (W - w) / 2.0, y: panel.y + panel.h + 14.0, w, h: 30.0 };
        g.fill(chip, 15.0, pal::SURFACE);
        // Flash the border green for a moment when a clip arrives.
        let border = match self.received {
            Some((when, _, _)) => mix(pal::GREEN, pal::BORDER, demo::ramp(when.elapsed().as_secs_f32(), 0.4, 1.6)),
            None => pal::BORDER,
        };
        g.stroke(chip, 15.0, border);
        g.fade(dot_alpha).dot(chip.x + 17.0, chip.y + 15.0, 3.0, dot);
        g.text(msg, &f.small, chip.x + 28.0, chip.y + (30.0 - th) / 2.0, tw + 2.0, pal::TEXT, false);
    }

    fn draw_footer(&mut self, g: &Gfx) {
        let f = &self.fonts;
        let top = H - FOOTER;
        g.fill(Rect { x: 0.0, y: top, w: W, h: 1.0 }, 0.0, pal::DIVIDER);

        let mid = top + FOOTER / 2.0;
        let buttons: &[(Button, &str, bool)] = match self.page {
            0 => &[(Button::Next, "Next", true)],
            p if p < PAGES - 1 => &[(Button::Back, "Back", false), (Button::Next, "Next", true)],
            _ => &[(Button::Back, "Back", false), (Button::Done, "Done", true)],
        };
        let mut right = W - PAD;
        for &(button, label, primary) in buttons.iter().rev() {
            let (tw, th) = g.measure(label, &f.button);
            let w = (tw + 32.0).max(76.0);
            let r = Rect { x: right - w, y: mid - 16.0, w, h: 32.0 };
            let hovered = self.hover == Some(button);
            let pressed = self.pressed == Some(button);
            if primary {
                let fill = if pressed { pal::ACCENT_PRESS } else if hovered { pal::ACCENT_HOVER } else { pal::ACCENT };
                g.fill(r, 7.0, fill);
                g.text(label, &f.button, r.x, r.y + (r.h - th) / 2.0, r.w, pal::WHITE, true);
            } else {
                if hovered || pressed {
                    g.fill(r, 7.0, pal::GHOST_HOVER);
                }
                g.stroke(r, 7.0, pal::BORDER_STRONG);
                g.text(label, &f.button, r.x, r.y + (r.h - th) / 2.0, r.w, pal::TEXT, true);
            }
            self.buttons.push((button, r));
            right -= w + 8.0;
        }

        // Status on the left, only when something's wrong (the step 2 pills show the routes).
        let problem = if !app::server_ok() {
            Some((pal::RED, "Couldn't start the server".to_owned(), false))
        } else if self.port_moved {
            let msg = if self.page == CONNECT_PAGE { "New port: scan this again" } else { "New port: rescan step 2" };
            Some((pal::AMBER, msg.to_owned(), false))
        } else if self.addrs.lan.is_none() && self.addrs.tailscale.is_none() {
            Some((pal::AMBER, "No network connection".to_owned(), false))
        } else if !self.firewall_ok {
            Some((pal::AMBER, "Firewall may block Wi-Fi".to_owned(), true))
        } else {
            None
        };
        if let Some((dot, status, fixable)) = problem {
            g.dot(PAD + 3.0, mid, 3.0, dot);
            let (tw, th) = g.measure(&status, &f.small);
            let room = right + 8.0 - 12.0 - (PAD + 14.0);
            g.text(&status, &f.small, PAD + 14.0, mid - th / 2.0, room, pal::TEXT3, false);
            if fixable {
                // A "Fix" link right after the message.
                let (lw, lh) = g.measure("Fix", &f.strong);
                let link = Rect { x: PAD + 14.0 + tw + 8.0, y: mid - 14.0, w: lw + 8.0, h: 28.0 };
                let color = if self.hover == Some(Button::FixFirewall) { pal::ACCENT_HOVER } else { pal::ACCENT };
                g.text("Fix", &f.strong, link.x + 4.0, mid - lh / 2.0, lw + 2.0, color, false);
                self.buttons.push((Button::FixFirewall, link));
            }
        }
    }
}

/// Builds a shape out of lines and cubic curves, in DIPs (offset like everything else `Gfx`
/// draws). Figures started with `move_to` are filled; `end` leaves one open, for strokes.
struct Path {
    sink: ID2D1GeometrySink,
    dx: f32,
    dy: f32,
    open: bool,
}

impl Path {
    fn pt(&self, x: f32, y: f32) -> Vector2 {
        Vector2 { X: x + self.dx, Y: y + self.dy }
    }
    fn move_to(&mut self, x: f32, y: f32) {
        self.end();
        unsafe { self.sink.BeginFigure(self.pt(x, y), D2D1_FIGURE_BEGIN_FILLED) };
        self.open = true;
    }
    fn line_to(&mut self, x: f32, y: f32) {
        unsafe { self.sink.AddLine(self.pt(x, y)) };
    }
    #[allow(clippy::too_many_arguments)]
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let bezier = D2D1_BEZIER_SEGMENT { point1: self.pt(x1, y1), point2: self.pt(x2, y2), point3: self.pt(x, y) };
        unsafe { self.sink.AddBezier(&bezier) };
    }
    fn close(&mut self) {
        if std::mem::take(&mut self.open) {
            unsafe { self.sink.EndFigure(D2D1_FIGURE_END_CLOSED) };
        }
    }
    fn end(&mut self) {
        if std::mem::take(&mut self.open) {
            unsafe { self.sink.EndFigure(D2D1_FIGURE_END_OPEN) };
        }
    }
}

/// Small drawing helper: everything in DIPs, with an opacity and offset that apply to whatever
/// is drawn through it (page transitions, and individual elements of the demo animation).
#[derive(Clone, Copy)]
struct Gfx<'a> {
    rt: &'a ID2D1RenderTarget,
    brush: &'a ID2D1SolidColorBrush,
    dw: &'a IDWriteFactory,
    k: f32,
    alpha: f32,
    dx: f32,
    dy: f32,
}

impl Gfx<'_> {
    /// Same helper, with opacity multiplied by `a`.
    fn fade(&self, a: f32) -> Self {
        Gfx { alpha: self.alpha * a.clamp(0.0, 1.0), ..*self }
    }

    /// Same helper, with everything moved by (dx, dy).
    fn shift(&self, dx: f32, dy: f32) -> Self {
        Gfx { dx: self.dx + dx, dy: self.dy + dy, ..*self }
    }

    fn paint_with(&self, rgb: u32) {
        unsafe {
            self.brush.SetColor(&color(rgb));
            self.brush.SetOpacity(self.alpha);
        }
    }

    fn rounded(&self, r: Rect, radius: f32) -> D2D1_ROUNDED_RECT {
        D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F { left: r.x + self.dx, top: r.y + self.dy, right: r.x + r.w + self.dx, bottom: r.y + r.h + self.dy },
            radiusX: radius,
            radiusY: radius,
        }
    }

    fn ring(&self, cx: f32, cy: f32, radius: f32, width: f32, rgb: u32) {
        self.paint_with(rgb);
        let ellipse = D2D1_ELLIPSE { point: Vector2 { X: cx + self.dx, Y: cy + self.dy }, radiusX: radius, radiusY: radius };
        unsafe { self.rt.DrawEllipse(&ellipse, self.brush, width, None) };
    }

    fn fill(&self, r: Rect, radius: f32, rgb: u32) {
        self.paint_with(rgb);
        unsafe { self.rt.FillRoundedRectangle(&self.rounded(r, radius), self.brush) };
    }

    /// 1px hairline just inside `r`.
    fn stroke(&self, r: Rect, radius: f32, rgb: u32) {
        self.paint_with(rgb);
        unsafe { self.rt.DrawRoundedRectangle(&self.rounded(r.inset(0.5), radius - 0.5), self.brush, 1.0, None) };
    }

    fn dot(&self, cx: f32, cy: f32, radius: f32, rgb: u32) {
        self.paint_with(rgb);
        let ellipse = D2D1_ELLIPSE { point: Vector2 { X: cx + self.dx, Y: cy + self.dy }, radiusX: radius, radiusY: radius };
        unsafe { self.rt.FillEllipse(&ellipse, self.brush) };
    }

    fn layout(&self, s: &str, format: &IDWriteTextFormat, width: f32, center: bool) -> Option<IDWriteTextLayout> {
        let key = (s.to_owned(), format.as_raw() as usize, width.max(1.0).to_bits(), center);
        if let Some(layout) = LAYOUTS.with_borrow(|l| l.get(&key).cloned()) {
            return Some(layout);
        }
        let wide: Vec<u16> = s.encode_utf16().collect();
        let layout = unsafe {
            let layout = self.dw.CreateTextLayout(&wide, format, width.max(1.0), 10_000.0).ok()?;
            let align = if center { DWRITE_TEXT_ALIGNMENT_CENTER } else { DWRITE_TEXT_ALIGNMENT_LEADING };
            let _ = layout.SetTextAlignment(align);
            layout
        };
        LAYOUTS.with_borrow_mut(|l| {
            if l.len() >= 512 {
                l.clear(); // e.g. after many address changes; it refills in a frame
            }
            l.insert(key, layout.clone());
        });
        Some(layout)
    }

    fn metrics(layout: &IDWriteTextLayout) -> DWRITE_TEXT_METRICS {
        let mut m = DWRITE_TEXT_METRICS::default();
        unsafe {
            let _ = layout.GetMetrics(&mut m);
        }
        m
    }

    /// Draws wrapped text and returns its height.
    fn text(&self, s: &str, format: &IDWriteTextFormat, x: f32, y: f32, width: f32, rgb: u32, center: bool) -> f32 {
        let Some(layout) = self.layout(s, format, width, center) else { return 0.0 };
        self.paint_with(rgb);
        unsafe {
            self.rt.DrawTextLayout(Vector2 { X: x + self.dx, Y: y + self.dy }, &layout, self.brush, D2D1_DRAW_TEXT_OPTIONS_NONE);
        }
        Self::metrics(&layout).height
    }

    /// Single-line size.
    fn measure(&self, s: &str, format: &IDWriteTextFormat) -> (f32, f32) {
        self.layout(s, format, 10_000.0, false)
            .map(|l| {
                let m = Self::metrics(&l);
                (m.widthIncludingTrailingWhitespace, m.height)
            })
            .unwrap_or((0.0, 0.0))
    }

    fn measure_wrapped(&self, s: &str, format: &IDWriteTextFormat, width: f32) -> f32 {
        self.layout(s, format, width, false).map(|l| Self::metrics(&l).height).unwrap_or(0.0)
    }

    fn shape(&self, build: impl FnOnce(&mut Path)) -> Option<ID2D1PathGeometry> {
        unsafe {
            let geometry = self.rt.GetFactory().ok()?.CreatePathGeometry().ok()?;
            let mut path = Path { sink: geometry.Open().ok()?, dx: self.dx, dy: self.dy, open: false };
            build(&mut path);
            path.end();
            path.sink.Close().ok()?;
            Some(geometry)
        }
    }

    fn fill_shape(&self, shape: &Option<ID2D1PathGeometry>, rgb: u32) {
        if let Some(shape) = shape {
            self.paint_with(rgb);
            unsafe { self.rt.FillGeometry(shape, self.brush, None::<&ID2D1Brush>) };
        }
    }

    /// Outline with round caps and joins.
    fn stroke_shape(&self, shape: &Option<ID2D1PathGeometry>, width: f32, rgb: u32) {
        let Some(shape) = shape else { return };
        self.paint_with(rgb);
        unsafe {
            let props = D2D1_STROKE_STYLE_PROPERTIES {
                startCap: D2D1_CAP_STYLE_ROUND,
                endCap: D2D1_CAP_STYLE_ROUND,
                dashCap: D2D1_CAP_STYLE_ROUND,
                lineJoin: D2D1_LINE_JOIN_ROUND,
                miterLimit: 1.0,
                dashStyle: D2D1_DASH_STYLE_SOLID,
                dashOffset: 0.0,
            };
            let style = self.rt.GetFactory().and_then(|f| f.CreateStrokeStyle(&props, None)).ok();
            self.rt.DrawGeometry(shape, self.brush, width, style.as_ref());
        }
    }

    fn line(&self, x1: f32, y1: f32, x2: f32, y2: f32, width: f32, rgb: u32) {
        self.paint_with(rgb);
        let (a, b) = (Vector2 { X: x1 + self.dx, Y: y1 + self.dy }, Vector2 { X: x2 + self.dx, Y: y2 + self.dy });
        unsafe { self.rt.DrawLine(a, b, self.brush, width, None) };
    }

    /// Draws with `m` applied on top of the current transform.
    fn transformed(&self, m: Matrix3x2, draw: impl FnOnce()) {
        unsafe {
            let mut old = Matrix3x2::identity();
            self.rt.GetTransform(&mut old);
            self.rt.SetTransform(&(m * old));
            draw();
            self.rt.SetTransform(&old);
        }
    }

    /// Draws clipped to a rounded rectangle.
    fn clipped(&self, r: Rect, radius: f32, draw: impl FnOnce()) {
        unsafe {
            let mask = self
                .rt
                .GetFactory()
                .and_then(|factory| factory.CreateRoundedRectangleGeometry(&self.rounded(r, radius)))
                .and_then(|geometry| geometry.cast::<ID2D1Geometry>());
            let (Ok(mask), Ok(layer)) = (mask, self.rt.CreateLayer(None)) else {
                return draw();
            };
            let params = D2D1_LAYER_PARAMETERS {
                // Only as big as the clip, so the software renderer composites a small layer.
                contentBounds: self.rounded(r, 0.0).rect,
                geometricMask: ManuallyDrop::new(Some(mask)),
                maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                maskTransform: Matrix3x2::identity(),
                opacity: 1.0,
                opacityBrush: ManuallyDrop::new(None),
                layerOptions: D2D1_LAYER_OPTIONS_NONE,
            };
            self.rt.PushLayer(&params, &layer);
            draw();
            self.rt.PopLayer();
            drop(ManuallyDrop::into_inner(params.geometricMask));
        }
    }

    /// Text under a soft Gaussian blur, `sigma` DIPs wide (0 = sharp). The text is drawn into an
    /// offscreen bitmap, blurred with Direct2D's effect into another, and that is cached, so a
    /// blur that isn't changing is just a bitmap draw.
    #[allow(clippy::too_many_arguments)]
    fn blurred_text(&self, s: &str, format: &IDWriteTextFormat, x: f32, y: f32, width: f32, rgb: u32, sigma: f32) {
        if sigma < 0.05 {
            self.text(s, format, x, y, width, rgb, false);
            return;
        }
        let key = BlurKey { target: self.rt.as_raw() as usize, text: s.to_owned(), rgb, sigma: (sigma * 100.0) as u32 };
        let cached = BLURS.with_borrow(|blurs| blurs.iter().find(|(k, ..)| *k == key).map(|(_, b, pad)| (b.clone(), *pad)));
        let blurred = cached.or_else(|| {
            let made = unsafe { self.blur(s, format, width, rgb, sigma) }?;
            BLURS.with_borrow_mut(|blurs| {
                if blurs.len() >= 8 {
                    blurs.remove(0);
                }
                blurs.push((key, made.0.clone(), made.1));
            });
            Some(made)
        });
        match blurred {
            Some((bitmap, pad)) => unsafe {
                let size = bitmap.GetSize();
                let (left, top) = (x - pad + self.dx, y - pad + self.dy);
                let dest = D2D_RECT_F { left, top, right: left + size.width, bottom: top + size.height };
                self.rt.DrawBitmap(&bitmap, Some(&dest as *const _), self.alpha, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None);
            },
            // No effects available: hide it behind dots instead.
            None => {
                self.text("\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}", format, x, y, width, pal::TEXT3, false);
            }
        }
    }

    /// Renders blurred text into a bitmap. Returns it with the padding around the text.
    unsafe fn blur(&self, s: &str, format: &IDWriteTextFormat, width: f32, rgb: u32, sigma: f32) -> Option<(ID2D1Bitmap, f32)> {
        let layout = self.layout(s, format, width, false)?;
        let m = Self::metrics(&layout);
        let pad = (sigma * 3.0).ceil();
        let size = D2D_SIZE_F { width: m.widthIncludingTrailingWhitespace + 2.0 * pad, height: m.height + 2.0 * pad };
        let canvas = || {
            self.rt
                .CreateCompatibleRenderTarget(Some(&size as *const _), None, None, D2D1_COMPATIBLE_RENDER_TARGET_OPTIONS_NONE)
                .ok()
        };
        let clear = D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.0 };

        // Sharp text on transparency.
        let sharp = canvas()?;
        let brush = sharp.CreateSolidColorBrush(&color(rgb), None).ok()?;
        sharp.BeginDraw();
        sharp.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE); // no ClearType on transparency
        sharp.Clear(Some(&clear));
        sharp.DrawTextLayout(Vector2 { X: pad, Y: pad }, &layout, &brush, D2D1_DRAW_TEXT_OPTIONS_NONE);
        sharp.EndDraw(None, None).ok()?;

        // Blurred into a second bitmap.
        let soft = canvas()?;
        let dc: ID2D1DeviceContext = soft.cast().ok()?;
        let effect = dc.CreateEffect(&CLSID_D2D1GaussianBlur).ok()?;
        effect.SetInput(0, &sharp.GetBitmap().ok()?, true);
        effect.SetValue(D2D1_GAUSSIANBLUR_PROP_STANDARD_DEVIATION.0 as u32, D2D1_PROPERTY_TYPE_FLOAT, &sigma.to_le_bytes()).ok()?;
        let image = effect.GetOutput().ok()?;
        soft.BeginDraw();
        soft.Clear(Some(&clear));
        dc.DrawImage(&image, None, None, D2D1_INTERPOLATION_MODE_LINEAR, D2D1_COMPOSITE_MODE_SOURCE_OVER);
        soft.EndDraw(None, None).ok()?;
        Some((soft.GetBitmap().ok()?, pad))
    }

    /// Pixel-aligned modules (with a 4-module quiet zone inside `card`) so edges are crisp.
    /// Drawn once into a bitmap, which is then copied pixel for pixel each frame.
    fn qr(&self, qr: &Qr, card: Rect) {
        let k = self.k;
        let card_px = (card.w * k).floor();
        let key = (self.rt.as_raw() as usize, k.to_bits(), qr.hash, card_px as u32);
        let cached = QR_BITMAPS.with_borrow(|c| c.iter().find(|(k, _)| *k == key).map(|(_, b)| b.clone()));
        let Some(bitmap) = cached.or_else(|| {
            let made = unsafe { self.render_qr(qr, card_px) }?;
            QR_BITMAPS.with_borrow_mut(|c| {
                if c.len() >= 4 {
                    c.remove(0);
                }
                c.push((key, made.clone()));
            });
            Some(made)
        }) else {
            return;
        };
        let left = ((card.x + self.dx) * k).round() / k;
        let top = ((card.y + self.dy) * k).round() / k;
        let dest = D2D_RECT_F { left, top, right: left + card_px / k, bottom: top + card_px / k };
        unsafe {
            self.rt.DrawBitmap(&bitmap, Some(&dest as *const _), self.alpha, D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR, None);
        }
    }

    unsafe fn render_qr(&self, qr: &Qr, card_px: f32) -> Option<ID2D1Bitmap> {
        let k = self.k;
        let size = D2D_SIZE_F { width: card_px / k, height: card_px / k };
        let pixels = D2D_SIZE_U { width: card_px as u32, height: card_px as u32 };
        let canvas = self
            .rt
            .CreateCompatibleRenderTarget(Some(&size as *const _), Some(&pixels as *const _), None, D2D1_COMPATIBLE_RENDER_TARGET_OPTIONS_NONE)
            .ok()?;
        let ink = canvas.CreateSolidColorBrush(&color(pal::QR_INK), None).ok()?;
        let module = (card_px / (qr.size + 8) as f32).floor().max(1.0);
        let origin = ((card_px - module * qr.size as f32) / 2.0).round();
        canvas.BeginDraw();
        canvas.Clear(Some(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.0 }));
        canvas.SetAntialiasMode(D2D1_ANTIALIAS_MODE_ALIASED);
        for row in 0..qr.size {
            let mut col = 0;
            while col < qr.size {
                if !qr.dark[row * qr.size + col] {
                    col += 1;
                    continue;
                }
                let start = col;
                while col < qr.size && qr.dark[row * qr.size + col] {
                    col += 1;
                }
                let rect = D2D_RECT_F {
                    left: (origin + start as f32 * module) / k,
                    top: (origin + row as f32 * module) / k,
                    right: (origin + col as f32 * module) / k,
                    bottom: (origin + (row + 1) as f32 * module) / k,
                };
                canvas.FillRectangle(&rect, &ink);
            }
        }
        canvas.EndDraw(None, None).ok()?;
        canvas.GetBitmap().ok()
    }
}
