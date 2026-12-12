//! Step 2's how-to animations, drawn in code like the step 3 demo:
//!
//!   trigger()   A phone and a hand doing the chosen trigger. The phone turns to show the part
//!               being pressed (around to its back for Back Tap, onto its side for the Action
//!               button), then turns back and shows that it synced.
//!   settings()  A tiny Settings screen doing what's left once the shortcut opens Settings:
//!               scroll down and pick the shortcut, or swipe to Shortcut and pick it.

use super::demo::{ease_in_out, ease_out_back, ramp, span, touch};
use super::{ease_out_cubic, mix, pal, Fonts, Gfx, Rect};
use crate::trigger::Trigger;
use std::cell::RefCell;
use windows::core::Interface;
use windows::Win32::Graphics::Direct2D::Common::{D2D1_COLOR_F, D2D_RECT_F, D2D_SIZE_F};
use windows::Win32::Graphics::Direct2D::*;
use windows_numerics::{Matrix3x2, Vector2};

pub const TRIGGER_LOOP: f32 = 4.8;
pub const SETTINGS_LOOP: f32 = 5.4;

const DEVICE: u32 = 0x1D1E22;
const BACK: u32 = 0x24262B;
const SIDE: u32 = 0x3A3D44;
const SIDE_BUTTON: u32 = 0x5A5E68;
const SCREEN: u32 = 0x0B0C0E;
const GROUP: u32 = 0x18191C;
const SEPARATOR: u32 = 0x25272C;
// The cartoon hand.
const SKIN: u32 = 0xF4CBA6;
const SKIN_SHADE: u32 = 0xE0A97F;
const SKIN_LIGHT: u32 = 0xFBDDC0;
const INK: u32 = 0x8C5A3B; // outlines
const NAIL: u32 = 0xFCE6D6;
const SLEEVE: u32 = 0x5E6AD2;
const CUFF: u32 = 0x7C87E2;
const SLEEVE_INK: u32 = 0x3D458F;
/// The hand is drawn at this scale (its own coordinates have the fingertip at 0,0).
const HAND_SCALE: f32 = 0.9;
const IOS_BLUE: u32 = 0x0A84FF;

const PHONE_W: f32 = 54.0;
const PHONE_H: f32 = 112.0;
const DEPTH: f32 = 10.0;
/// How far the phone turns to show its side for the Action button, in degrees.
const SIDE_TURN: f32 = 55.0;
/// Action button: pressed down, then released.
const HOLD: (f32, f32) = (1.3, 2.2);
/// Where the buttons sit down the phone's sides, as (top, height) fractions of its height.
const ACTION_BUTTON: (f32, f32) = (0.19, 0.09);
const VOLUME: [(f32, f32); 2] = [(0.32, 0.14), (0.49, 0.14)];
const POWER: (f32, f32) = (0.3, 0.2);

/// When the finger lands, for Back Tap.
fn taps(trigger: Trigger) -> &'static [f32] {
    match trigger {
        Trigger::DoubleTap => &[1.45, 1.72],
        Trigger::TripleTap => &[1.4, 1.62, 1.84],
        Trigger::ActionButton => &[],
    }
}

/// How far the phone has turned around its vertical axis, in degrees.
fn turn(t: f32, trigger: Trigger) -> f32 {
    match trigger {
        Trigger::ActionButton => SIDE_TURN * ease_in_out(ramp(t, 0.35, 0.85)) * (1.0 - ease_in_out(ramp(t, 2.6, 3.1))),
        _ => 180.0 * ease_in_out(ramp(t, 0.35, 0.95)) + 180.0 * ease_in_out(ramp(t, 2.55, 3.15)),
    }
}

/// 0 = hand out of view, 1 = at the phone.
fn reach(t: f32, trigger: Trigger) -> f32 {
    let (arrive, leave) = if trigger == Trigger::ActionButton { (0.8, 2.3) } else { (0.9, 2.12) };
    ease_out_cubic(ramp(t, arrive, arrive + 0.38)) * (1.0 - ease_in_out(ramp(t, leave, leave + 0.36)))
}

/// 1 while the fingertip is touching the phone.
fn contact(t: f32, trigger: Trigger) -> f32 {
    match trigger {
        Trigger::ActionButton => span(t, HOLD.0 - 0.12, HOLD.0, HOLD.1, HOLD.1 + 0.1),
        _ => taps(trigger).iter().map(|&at| span(t, at - 0.08, at - 0.015, at + 0.03, at + 0.1)).sum::<f32>().min(1.0),
    }
}

pub fn trigger(g: &Gfx, f: &Fonts, panel: Rect, t: f32, trigger: Trigger) {
    let action = trigger == Trigger::ActionButton;
    let degrees = turn(t, trigger);
    let (s, c) = degrees.to_radians().sin_cos();

    // The phone: slides right a little to make room for the hand on the left (Action button),
    // jolts on each back tap, and buzzes when the press registers.
    let twist = if action { degrees / SIDE_TURN } else { 0.0 };
    let jolt: f32 = taps(trigger)
        .iter()
        .map(|&at| {
            let d = t - at;
            if (0.0..0.14).contains(&d) { (d / 0.14 * std::f32::consts::PI).sin() } else { 0.0 }
        })
        .sum();
    let buzz = if action { (t * 90.0).sin() * span(t, HOLD.1 - 0.05, HOLD.1, HOLD.1 + 0.12, HOLD.1 + 0.2) } else { 0.0 };
    let cx = panel.x + panel.w / 2.0 + 16.0 * twist;
    let cy = panel.y + panel.h * 0.47;
    let pg = g.shift(1.2 * buzz, -1.5 * jolt);

    // Projection of a phone turned by `degrees`: its face shrinks to |cos|, and one side edge
    // (DEPTH thick) comes into view at |sin|: the left edge while turning one way, the right
    // edge the other way.
    let face_w = PHONE_W * c.abs();
    let side_w = DEPTH * s.abs();
    let left = cx - (face_w + side_w) / 2.0;
    let side_on_left = s * c > 0.0;
    let (face_x, side_x) = if side_on_left { (left + side_w, left) } else { (left, left + face_w) };
    let top = cy - PHONE_H / 2.0;

    // Soft floor shadow.
    let shadow_w = (face_w + side_w) * 0.85;
    g.fade(0.3).fill(Rect { x: cx - shadow_w / 2.0, y: top + PHONE_H + 11.0, w: shadow_w, h: 4.0 }, 2.0, 0x050506);

    // The edge.
    let press = contact(t, trigger);
    if side_w > 0.3 {
        let edge = Rect { x: side_x, y: top + 5.0, w: side_w, h: PHONE_H - 10.0 };
        pg.fill(edge, (side_w / 2.0).min(3.0), SIDE);
        let strip = |(at, len): (f32, f32), rgb: u32, inset: f32| {
            let r = Rect { x: side_x + side_w * 0.22 + inset, y: top + PHONE_H * at, w: side_w * 0.56, h: PHONE_H * len };
            pg.fill(r, (side_w * 0.28).min(2.0), rgb);
        };
        if s > 0.0 {
            // Left edge: Action button and volume buttons.
            let lit = if action { press } else { 0.0 };
            strip(ACTION_BUTTON, mix(SIDE_BUTTON, pal::ACCENT, lit.max(0.6 * twist * ramp(t, 0.9, 1.2))), 0.6 * lit);
            for v in VOLUME {
                strip(v, SIDE_BUTTON, 0.0);
            }
        } else {
            strip(POWER, SIDE_BUTTON, 0.0);
        }
    }

    // The face (front or back), squeezed horizontally to fake the turn.
    if face_w > 0.3 {
        let phone = Rect { x: cx - PHONE_W / 2.0, y: top, w: PHONE_W, h: PHONE_H };
        let m = Matrix3x2::scale_around(c.abs(), 1.0, Vector2 { X: phone.x + pg.dx, Y: 0.0 })
            * Matrix3x2::translation(face_x - phone.x, 0.0);
        pg.transformed(m, || {
            if c >= 0.0 {
                front(&pg, f, phone, t);
            } else {
                back(&pg, phone, t, trigger);
            }
        });
    }

    // The hand: from the bottom right to tap the back, or from the left to press the side.
    let (target, angle) = if action {
        let button_y = top + PHONE_H * (ACTION_BUTTON.0 + ACTION_BUTTON.1 / 2.0);
        ((side_x - 1.0 + 0.8 * press + pg.dx, button_y + pg.dy), 58.0f32)
    } else {
        ((cx + 1.5 + pg.dx, top + PHONE_H * 0.43 + pg.dy), -18.0f32)
    };
    let a = angle.to_radians();
    let away = (-a.sin(), a.cos()); // from the fingertip back toward the wrist
    let gap = 7.0 * (1.0 - press) + 110.0 * (1.0 - reach(t, trigger));
    let tip = (target.0 + away.0 * gap, target.1 + away.1 * gap);
    if gap < 110.0 {
        hand(g, tip, angle);
    }

    // Action button: a ring fills in while it's held.
    if action {
        let hold = ramp(t, HOLD.0, HOLD.1);
        let fade = span(t, HOLD.0 - 0.05, HOLD.0 + 0.05, HOLD.1, HOLD.1 + 0.3);
        if fade > 0.0 {
            let (x, y) = (target.0 - g.dx, target.1 - g.dy);
            g.fade(fade * 0.9).ring(x, y, 9.0 + 5.0 * hold, 1.5, pal::ACCENT);
            g.fade(fade * 0.18 * hold).dot(x, y, 9.0 + 5.0 * hold, pal::ACCENT);
        }
    }
}

/// Phone front: screen, island, a few faint lines of content, and a "Synced" banner after.
fn front(g: &Gfx, f: &Fonts, phone: Rect, t: f32) {
    g.fill(phone, 14.0, DEVICE);
    g.stroke(phone, 14.0, pal::BORDER_STRONG);
    let screen = phone.inset(3.5);
    g.fill(screen, 11.0, SCREEN);
    g.fill(Rect { x: phone.x + phone.w / 2.0 - 8.0, y: phone.y + 7.5, w: 16.0, h: 5.0 }, 2.5, DEVICE);
    for (i, w) in [30.0, 38.0, 24.0, 34.0].into_iter().enumerate() {
        g.fill(Rect { x: screen.x + 6.0, y: screen.y + 40.0 + 9.0 * i as f32, w, h: 3.5 }, 1.75, 0x1A1B1F);
    }

    let show = span(t, 3.2, 3.45, 4.35, 4.6);
    if show > 0.0 {
        let pop = ease_out_back(ramp(t, 3.2, 3.55));
        let banner = Rect { x: screen.x + 2.0, y: screen.y + 13.0 - 6.0 * (1.0 - pop), w: screen.w - 4.0, h: 15.0 };
        let bg = g.fade(show);
        bg.fill(banner, 7.5, 0x26282D);
        let (tw, th) = g.measure("Synced", &f.micro_strong);
        let x = banner.x + (banner.w - (4.0 + 3.0 + tw)) / 2.0;
        bg.dot(x + 2.0, banner.y + banner.h / 2.0, 2.0, pal::GREEN);
        bg.text("Synced", &f.micro_strong, x + 7.0, banner.y + (banner.h - th) / 2.0, tw + 4.0, pal::TEXT, false);
    }
}

/// Phone back: camera bump, and ripples where the finger taps.
fn back(g: &Gfx, phone: Rect, t: f32, trigger: Trigger) {
    g.fill(phone, 14.0, BACK);
    g.stroke(phone, 14.0, pal::BORDER_STRONG);
    let bump = Rect { x: phone.x + 5.0, y: phone.y + 5.0, w: 22.0, h: 22.0 };
    g.fill(bump, 7.0, 0x2E3036);
    g.stroke(bump, 7.0, 0x3A3D44);
    for (x, y) in [(11.0, 11.0), (11.0, 21.0), (21.0, 16.0)] {
        g.dot(phone.x + x, phone.y + y, 3.6, 0x0B0C0E);
        g.ring(phone.x + x, phone.y + y, 3.6, 1.0, 0x45484F);
    }
    let (cx, cy) = (phone.x + phone.w / 2.0, phone.y + phone.h * 0.43);
    g.fade(0.5).ring(cx, cy, 6.0, 1.0, 0x3A3D44);
    for &at in taps(trigger) {
        let r = ramp(t, at, at + 0.45);
        if r > 0.0 && r < 1.0 {
            g.fade((1.0 - r) * 0.9).ring(cx, cy, 6.0 + 16.0 * ease_out_cubic(r), 1.5, pal::ACCENT);
        }
    }
}

/// The hand's bitmap: (render target, DPI scale) it was made for, and the bitmap.
type HandCache = Option<((usize, u32), ID2D1Bitmap)>;

thread_local! {
    static HAND: RefCell<HandCache> = const { RefCell::new(None) };
}

/// Where the fingertip sits in the hand bitmap, and the bitmap's size (DIPs, unscaled hand).
const HAND_ORIGIN: (f32, f32) = (22.0, 6.0);
const HAND_BOX: (f32, f32) = (72.0, 160.0);

pub fn forget_hand() {
    HAND.with_borrow_mut(|h| *h = None);
}

/// A cartoon right hand, seen from the back, pointing its index finger. The fingertip is at
/// `tip`, and the hand is rotated by `angle` degrees (0 = pointing straight up).
///
/// It's a dozen curved shapes, so it's drawn once into a bitmap, which is then just moved and
/// rotated each frame.
fn hand(g: &Gfx, tip: (f32, f32), angle: f32) {
    let key = (g.rt.as_raw() as usize, g.k.to_bits());
    let cached = HAND.with_borrow(|h| h.as_ref().filter(|(k, _)| *k == key).map(|(_, b)| b.clone()));
    let Some(bitmap) = cached.or_else(|| {
        let made = unsafe { render_hand(g) }?;
        HAND.with_borrow_mut(|h| *h = Some((key, made.clone())));
        Some(made)
    }) else {
        return;
    };
    let center = Vector2 { X: tip.0, Y: tip.1 };
    let m = Matrix3x2::scale_around(HAND_SCALE, HAND_SCALE, center) * Matrix3x2::rotation_around(angle, center);
    let (left, top) = (tip.0 - HAND_ORIGIN.0, tip.1 - HAND_ORIGIN.1);
    let dest = D2D_RECT_F { left, top, right: left + HAND_BOX.0, bottom: top + HAND_BOX.1 };
    g.transformed(m, || unsafe {
        g.rt.DrawBitmap(&bitmap, Some(&dest as *const _), g.alpha, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None);
    });
}

unsafe fn render_hand(g: &Gfx) -> Option<ID2D1Bitmap> {
    let size = D2D_SIZE_F { width: HAND_BOX.0, height: HAND_BOX.1 };
    let canvas = g.rt.CreateCompatibleRenderTarget(Some(&size as *const _), None, None, D2D1_COMPATIBLE_RENDER_TARGET_OPTIONS_NONE).ok()?;
    canvas.BeginDraw();
    canvas.Clear(Some(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.0 }));
    // Draw in the hand's own coordinates, with the fingertip at (0, 0).
    let hg = Gfx { rt: &canvas, alpha: 1.0, dx: HAND_ORIGIN.0, dy: HAND_ORIGIN.1, ..*g };
    draw_hand(&hg);
    canvas.EndDraw(None, None).ok()?;
    canvas.GetBitmap().ok()
}

fn draw_hand(hg: &Gfx) {
    let outline = 1.4;
    {
        // Sleeve and cuff (under the wrist).
        let sleeve = hg.shape(|p| rounded(p, -10.5, 80.0, 41.0, 70.0, 6.0));
        hg.fill_shape(&sleeve, SLEEVE);
        hg.stroke_shape(&sleeve, outline, SLEEVE_INK);

        // Silhouette: index finger, the knuckles of the curled fingers, the pinky edge, the
        // wrist, and the thumb side of the fist.
        let body = hg.shape(|p| {
            p.move_to(-6.5, 34.0);
            p.line_to(-6.5, 6.5);
            p.curve_to(-6.5, -2.2, 6.5, -2.2, 6.5, 6.5); // fingertip
            p.line_to(6.5, 31.0);
            p.curve_to(8.5, 26.5, 16.5, 26.5, 18.0, 32.0); // middle knuckle
            p.curve_to(19.5, 28.5, 26.5, 29.0, 27.5, 35.0); // ring knuckle
            p.curve_to(29.0, 32.5, 34.5, 34.5, 34.5, 40.0); // pinky knuckle
            p.curve_to(36.0, 50.0, 33.0, 62.0, 27.5, 70.0); // pinky edge of the hand
            p.curve_to(26.0, 73.0, 25.5, 77.0, 25.5, 84.0);
            p.line_to(-5.0, 84.0);
            p.curve_to(-5.0, 77.0, -8.0, 72.0, -10.0, 66.0); // wrist, thumb side
            p.curve_to(-13.0, 58.0, -12.0, 46.0, -9.0, 40.0);
            p.curve_to(-8.0, 37.0, -7.0, 35.5, -6.5, 34.0);
            p.close();
        });
        hg.fill_shape(&body, SKIN);

        // Soft shading: down the far side of the finger, and under the curled fingers.
        let shade = hg.shape(|p| {
            p.move_to(6.5, 8.0);
            p.line_to(6.5, 31.0);
            p.curve_to(5.0, 30.0, 3.5, 24.0, 3.8, 9.0);
            p.close();
            p.move_to(6.5, 45.0);
            p.curve_to(14.0, 49.0, 25.0, 50.5, 33.8, 47.0);
            p.curve_to(33.0, 56.0, 30.5, 63.0, 27.5, 69.0);
            p.curve_to(20.0, 62.0, 12.0, 56.0, 6.5, 45.0);
            p.close();
        });
        hg.fade(0.55).fill_shape(&shade, SKIN_SHADE);
        let shine = hg.shape(|p| rounded(p, -4.6, 13.0, 2.6, 17.0, 1.3));
        hg.fade(0.7).fill_shape(&shine, SKIN_LIGHT);
        hg.stroke_shape(&body, outline, INK);

        // Fingernail.
        let nail = hg.shape(|p| {
            p.move_to(-4.0, 11.0);
            p.line_to(-4.0, 5.5);
            p.curve_to(-4.0, 1.4, 4.0, 1.4, 4.0, 5.5);
            p.line_to(4.0, 11.0);
            p.curve_to(4.0, 12.6, -4.0, 12.6, -4.0, 11.0);
            p.close();
        });
        hg.fill_shape(&nail, NAIL);
        hg.fade(0.45).stroke_shape(&nail, 0.8, INK);
        hg.fade(0.8).dot(-1.6, 5.2, 0.9, 0xFFFFFF);

        // Creases: finger joints, the gaps between the curled fingers, and where they fold.
        let creases = hg.shape(|p| {
            for y in [18.5, 28.0] {
                p.move_to(-2.8, y);
                p.curve_to(-1.0, y + 1.3, 1.0, y + 1.3, 2.8, y);
                p.end();
            }
            p.move_to(18.0, 32.5);
            p.curve_to(17.6, 37.0, 17.2, 41.0, 16.6, 45.5);
            p.end();
            p.move_to(27.5, 35.5);
            p.curve_to(27.2, 40.0, 26.8, 43.5, 26.2, 47.5);
            p.end();
            p.move_to(6.5, 44.5);
            p.curve_to(14.0, 48.5, 25.0, 50.0, 33.6, 46.5);
            p.end();
        });
        hg.fade(0.6).stroke_shape(&creases, 1.1, INK);

        // Thumb, tucked across the front of the fist, with a little shadow under it.
        let thumb = |dx: f32, dy: f32| {
            hg.shape(|p| {
                p.move_to(-11.0 + dx, 66.0 + dy);
                p.curve_to(-15.0 + dx, 58.0 + dy, -13.0 + dx, 49.0 + dy, -7.0 + dx, 45.5 + dy);
                p.curve_to(-3.0 + dx, 43.5 + dy, 4.0 + dx, 43.0 + dy, 8.0 + dx, 44.5 + dy);
                p.curve_to(11.5 + dx, 46.0 + dy, 11.0 + dx, 51.5 + dy, 7.0 + dx, 52.0 + dy); // tip
                p.curve_to(2.0 + dx, 52.8 + dy, -2.0 + dx, 54.5 + dy, -4.0 + dx, 59.0 + dy);
                p.curve_to(-5.5 + dx, 62.0 + dy, -6.0 + dx, 66.0 + dy, -6.0 + dx, 70.0 + dy);
                p.close();
            })
        };
        hg.fade(0.45).fill_shape(&thumb(1.2, 1.6), SKIN_SHADE);
        let thumb = thumb(0.0, 0.0);
        hg.fill_shape(&thumb, SKIN);
        hg.stroke_shape(&thumb, outline, INK);
        let thumbnail = hg.shape(|p| rounded(p, 2.8, 45.4, 5.2, 3.6, 1.7));
        hg.fill_shape(&thumbnail, NAIL);
        hg.fade(0.45).stroke_shape(&thumbnail, 0.7, INK);

        // Cuff on top, so the wrist disappears into the sleeve.
        let cuff = hg.shape(|p| rounded(p, -12.0, 78.0, 44.0, 9.0, 3.5));
        hg.fill_shape(&cuff, CUFF);
        hg.stroke_shape(&cuff, outline, SLEEVE_INK);
    }
}

/// A rounded rectangle as a path figure.
fn rounded(p: &mut super::Path, x: f32, y: f32, w: f32, h: f32, r: f32) {
    let k = r * 0.45; // control-point inset for a near-circular corner
    p.move_to(x + r, y);
    p.line_to(x + w - r, y);
    p.curve_to(x + w - k, y, x + w, y + k, x + w, y + r);
    p.line_to(x + w, y + h - r);
    p.curve_to(x + w, y + h - k, x + w - k, y + h, x + w - r, y + h);
    p.line_to(x + r, y + h);
    p.curve_to(x + k, y + h, x, y + h - k, x, y + h - r);
    p.line_to(x, y + r);
    p.curve_to(x, y + k, x + k, y, x + r, y);
    p.close();
}

/// A tiny Settings screen showing what to pick once the shortcut has opened Settings.
pub fn settings(g: &Gfx, f: &Fonts, screen: Rect, t: f32, trigger: Trigger, shortcut: &str) {
    g.fill(screen, 10.0, SCREEN);
    let cg = g.fade(span(t, 0.0, 0.3, SETTINGS_LOOP - 0.45, SETTINGS_LOOP - 0.1));
    g.clipped(screen, 10.0, || match trigger {
        Trigger::ActionButton => action_settings(&cg, f, screen, t, shortcut),
        _ => back_tap_settings(&cg, f, screen, t, trigger, shortcut),
    });
    g.stroke(screen, 10.0, pal::BORDER_STRONG);
}

fn check(g: &Gfx, x: f32, y: f32) {
    g.line(x, y, x + 2.5, y + 2.5, 1.3, IOS_BLUE);
    g.line(x + 2.5, y + 2.5, x + 7.0, y - 2.5, 1.3, IOS_BLUE);
}

/// Back Tap → Double/Triple Tap: scroll to the bottom, tap the shortcut, the check moves to it.
fn back_tap_settings(g: &Gfx, f: &Fonts, s: Rect, t: f32, trigger: Trigger, shortcut: &str) {
    const ROW: f32 = 15.0;
    const NAV: f32 = 17.0;
    const ACTIONS: [&str; 15] = [
        "None",
        "App Switcher",
        "Camera",
        "Control Center",
        "Flashlight",
        "Home",
        "Lock Screen",
        "Mute",
        "Notification Center",
        "Screenshot",
        "Shake",
        "Siri",
        "Spotlight",
        "Volume Down",
        "Volume Up",
    ];
    let content_h = 4.0 + ROW * ACTIONS.len() as f32 + 18.0 + ROW + 6.0;
    let scroll = (content_h - (s.h - NAV)) * ease_in_out(ramp(t, 0.5, 2.0));
    let tap_at = 2.35;
    let picked = ramp(t, tap_at + 0.05, tap_at + 0.12);
    let (x, w) = (s.x + 5.0, s.w - 10.0);
    let mut y = s.y + NAV + 4.0 - scroll;

    let row = |y: f32, label: &str, checked: f32| {
        let (_, th) = g.measure(label, &f.micro);
        g.text(label, &f.micro, x + 6.0, y + (ROW - th) / 2.0, w - 22.0, pal::TEXT, false);
        if checked > 0.0 {
            check(&g.fade(checked), x + w - 12.0, y + ROW / 2.0);
        }
    };
    g.fill(Rect { x, y, w, h: ROW * ACTIONS.len() as f32 }, 6.0, GROUP);
    for (i, label) in ACTIONS.into_iter().enumerate() {
        let ry = y + ROW * i as f32;
        if ry + ROW < s.y + NAV || ry > s.y + s.h {
            continue; // scrolled out of view
        }
        if i > 0 {
            g.fill(Rect { x: x + 6.0, y: ry, w: w - 6.0, h: 0.6 }, 0.0, SEPARATOR);
        }
        row(ry, label, if i == 0 { 1.0 - picked } else { 0.0 });
    }
    y += ROW * ACTIONS.len() as f32 + 18.0;
    g.text("SHORTCUTS", &f.micro, x + 6.0, y - 12.0, w, pal::TEXT3, false);
    let target = Rect { x, y, w, h: ROW };
    g.fill(target, 6.0, GROUP);
    g.fade(span(t, tap_at - 0.05, tap_at, tap_at + 0.15, tap_at + 0.45)).fill(target, 6.0, 0x2C2E34);
    row(y, shortcut, picked);
    touch(g, x + w * 0.45, y + ROW / 2.0, t, tap_at);

    // Navigation bar, over the scrolling list.
    g.fill(Rect { x: s.x, y: s.y, w: s.w, h: NAV }, 0.0, SCREEN);
    g.fill(Rect { x: s.x, y: s.y + NAV - 0.6, w: s.w, h: 0.6 }, 0.0, SEPARATOR);
    let title = if trigger == Trigger::TripleTap { "Triple Tap" } else { "Double Tap" };
    let (_, th) = g.measure(title, &f.micro_strong);
    g.text(title, &f.micro_strong, s.x, s.y + (NAV - th) / 2.0, s.w, pal::TEXT, true);
    g.line(s.x + 9.0, s.y + NAV / 2.0, s.x + 12.0, s.y + NAV / 2.0 - 3.0, 1.2, IOS_BLUE);
    g.line(s.x + 9.0, s.y + NAV / 2.0, s.x + 12.0, s.y + NAV / 2.0 + 3.0, 1.2, IOS_BLUE);
}

/// Action Button: swipe through the actions to Shortcut, then choose the shortcut.
fn action_settings(g: &Gfx, f: &Fonts, s: Rect, t: f32, shortcut: &str) {
    const MODES: [&str; 6] = ["Silent Mode", "Focus", "Camera", "Flashlight", "Voice Memo", "Shortcut"];
    const SWIPES: [f32; 5] = [0.5, 0.8, 1.1, 1.4, 1.7];
    const STEP: f32 = 44.0;
    let cx = s.x + s.w / 2.0;

    g.text("Action Button", &f.micro_strong, s.x, s.y + 6.0, s.w, pal::TEXT, true);

    // The carousel: each swipe moves one action along.
    let pos: f32 = SWIPES.iter().map(|&at| ease_in_out(ramp(t, at, at + 0.26))).sum();
    for (i, name) in MODES.into_iter().enumerate() {
        let d = i as f32 - pos;
        if d.abs() > 2.5 {
            continue;
        }
        let near = (1.0 - d.abs()).max(0.0);
        let size = 18.0 + 6.0 * near;
        let tile = Rect { x: cx + d * STEP - size / 2.0, y: s.y + 35.0 - size / 2.0, w: size, h: size };
        let tg = g.fade(0.35 + 0.65 * near);
        let shortcut_tile = i == MODES.len() - 1;
        tg.fill(tile, size * 0.28, if shortcut_tile { pal::ACCENT } else { 0x2C2E33 });
        if shortcut_tile {
            tg.stroke(tile.inset(size * 0.27), size * 0.12, pal::WHITE);
        } else {
            tg.dot(tile.x + size / 2.0, tile.y + size / 2.0, size * 0.16, 0x6A6E78);
        }
        if near > 0.5 {
            let lg = g.fade((near - 0.5) * 2.0);
            lg.text(name, &f.micro_strong, s.x, s.y + 50.0, s.w, pal::TEXT, true);
        }
    }
    for i in 0..MODES.len() {
        let x = cx + (i as f32 - (MODES.len() - 1) as f32 / 2.0) * 5.0;
        let on = (1.0 - (i as f32 - pos).abs()).max(0.0);
        g.dot(x, s.y + 64.5, 1.3, mix(0x3A3D44, pal::TEXT, on));
    }
    // A finger swiping left for each step.
    for &at in &SWIPES {
        let a = span(t, at - 0.06, at, at + 0.2, at + 0.3);
        if a > 0.0 {
            let u = ease_in_out(ramp(t, at, at + 0.26));
            g.fade(a * 0.35).dot(cx + 16.0 - 32.0 * u, s.y + 35.0, 7.0, pal::WHITE);
        }
    }

    // Then "Choose a Shortcut…" appears, gets tapped, and shows the pick.
    let tap_at = 2.65;
    let pill = Rect { x: s.x + 10.0, y: s.y + 70.0, w: s.w - 20.0, h: 13.0 };
    let shown = ramp(t, 2.05, 2.3);
    if shown > 0.0 {
        let pg = g.fade(shown);
        pg.fill(pill, 6.5, 0x1F2024);
        pg.fade(span(t, tap_at - 0.05, tap_at, tap_at + 0.15, tap_at + 0.45)).fill(pill, 6.5, 0x2C2E34);
        let picked = ramp(t, tap_at + 0.1, tap_at + 0.3);
        let choose = "Choose a Shortcut\u{2026}";
        let (_, ch) = g.measure(choose, &f.micro);
        pg.fade(1.0 - picked).text(choose, &f.micro, pill.x, pill.y + (pill.h - ch) / 2.0, pill.w, IOS_BLUE, true);
        let (_, ph) = g.measure(shortcut, &f.micro_strong);
        pg.fade(picked).text(shortcut, &f.micro_strong, pill.x, pill.y + (pill.h - ph) / 2.0, pill.w, pal::TEXT, true);
        touch(g, pill.x + pill.w / 2.0, pill.y + pill.h / 2.0, t, tap_at);
    }
}
