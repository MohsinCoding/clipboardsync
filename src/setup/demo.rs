//! The "Try it out" demo: copy on the phone → back-tap (double or triple) or press the Action
//! button → "Always Allow" (first time only) → data flies to the PC → Ctrl+V → the text pops in.
//!
//! Drawn entirely in code from a single time value `t` (seconds into the loop), so the scene is
//! stateless: each element just asks "how far through my moment am I?". No video, no assets.

use super::{ease_out_cubic, mix, pal, Fonts, Gfx, Rect};
use crate::trigger::Trigger;

pub const LOOP: f32 = 9.4;

/// The caption steps, by start time. Step 2's text depends on the trigger.
const STEPS: [(f32, &str); 5] = [
    (0.0, "Copy any text on your iPhone"),
    (2.2, ""),
    (2.9, "First time only: tap \u{201C}Always Allow\u{201D}"),
    (4.15, "It's sent to your PC over Tailscale"),
    (5.6, "Paste anywhere with Ctrl+V"),
];

const SAMPLE: &str = "Dinner at 7?";
/// When the Action button is held down.
const PRESS: (f32, f32) = (2.3, 2.85);

/// When each back tap lands.
fn taps(trigger: Trigger) -> &'static [f32] {
    match trigger {
        Trigger::DoubleTap => &[2.35, 2.65],
        Trigger::TripleTap => &[2.3, 2.5, 2.7],
        Trigger::ActionButton => &[],
    }
}

const IOS_BLUE: u32 = 0x0A84FF;
const DEVICE: u32 = 0x1D1E22;
const SCREEN: u32 = 0x0B0C0E;
const LINE: u32 = 0x24262B;

/// 0 before `a`, 1 after `b`, linear in between.
pub fn ramp(t: f32, a: f32, b: f32) -> f32 {
    ((t - a) / (b - a)).clamp(0.0, 1.0)
}

/// Fades in over [a, b] and out over [c, d].
pub(super) fn span(t: f32, a: f32, b: f32, c: f32, d: f32) -> f32 {
    ramp(t, a, b) * (1.0 - ramp(t, c, d))
}

pub(super) fn ease_in_out(t: f32) -> f32 {
    if t < 0.5 {
        4.0 * t * t * t
    } else {
        1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
    }
}

/// Overshoots slightly, for "pop" entrances.
pub(super) fn ease_out_back(t: f32) -> f32 {
    let (c1, c3) = (1.70158, 2.70158);
    1.0 + c3 * (t - 1.0).powi(3) + c1 * (t - 1.0).powi(2)
}

pub(super) fn scaled(r: Rect, s: f32) -> Rect {
    let (cx, cy) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
    Rect { x: cx - r.w * s / 2.0, y: cy - r.h * s / 2.0, w: r.w * s, h: r.h * s }
}

/// A fingertip tapping at (cx, cy) at time `at`: a soft dot plus a ripple.
pub(super) fn touch(g: &Gfx, cx: f32, cy: f32, t: f32, at: f32) {
    let a = span(t, at - 0.14, at - 0.02, at + 0.1, at + 0.3);
    if a > 0.0 {
        g.fade(a * 0.35).dot(cx, cy, 8.0, pal::WHITE);
    }
    let r = ramp(t, at, at + 0.35);
    if r > 0.0 && r < 1.0 {
        g.fade((1.0 - r) * 0.5).ring(cx, cy, 8.0 + 10.0 * r, 1.5, pal::WHITE);
    }
}

pub fn draw(g: &Gfx, f: &Fonts, p: Rect, t: f32, trigger: Trigger) {
    caption(g, f, p, t, trigger);

    let phone = Rect { x: p.x + 30.0, y: p.y + 24.0, w: 92.0, h: 186.0 };
    let monitor = Rect { x: p.x + 160.0, y: p.y + 50.0, w: 166.0, h: 108.0 };

    // Back taps: ripples spread from the phone (drawn first, behind it).
    for &at in taps(trigger) {
        let r = ramp(t, at, at + 0.55);
        if r > 0.0 && r < 1.0 {
            let (cx, cy) = (phone.x + phone.w / 2.0, phone.y + phone.h / 2.0);
            g.fade((1.0 - r) * 0.9).ring(cx, cy, 40.0 + 42.0 * ease_out_cubic(r), 2.0, pal::ACCENT);
        }
    }

    data_path(g, phone, monitor, p, t);
    draw_phone(g, f, phone, t, trigger);
    draw_monitor(g, f, monitor, t);
}

/// Numbered step caption along the bottom, with progress dots.
fn caption(g: &Gfx, f: &Fonts, p: Rect, t: f32, trigger: Trigger) {
    let top = p.y + p.h - 46.0;
    g.fill(Rect { x: p.x + 1.0, y: top, w: p.w - 2.0, h: 1.0 }, 0.0, pal::BORDER);
    let idx = STEPS.iter().rposition(|(start, _)| t >= *start).unwrap_or(0);
    let start = STEPS[idx].0;
    let end = STEPS.get(idx + 1).map_or(LOOP, |s| s.0);
    let cg = g.fade(ramp(t, start, start + 0.18) * (1.0 - ramp(t, end - 0.18, end)));
    let cy = top + 23.0;

    cg.dot(p.x + 26.0, cy, 9.0, pal::ACCENT);
    let num = (idx + 1).to_string();
    let (_, nh) = g.measure(&num, &f.tiny_strong);
    cg.text(&num, &f.tiny_strong, p.x + 17.0, cy - nh / 2.0, 18.0, pal::WHITE, true);
    let text = if idx == 1 { trigger.caption() } else { STEPS[idx].1 };
    let (_, ch) = g.measure(text, &f.small);
    cg.text(text, &f.small, p.x + 44.0, cy - ch / 2.0, p.w - 44.0 - 66.0, pal::TEXT, false);

    for i in 0..STEPS.len() {
        let x = p.x + p.w - 18.0 - (STEPS.len() - 1 - i) as f32 * 10.0;
        let c = if i == idx {
            pal::ACCENT
        } else if i < idx {
            mix(pal::TRACK, pal::ACCENT, 0.45)
        } else {
            pal::TRACK
        };
        g.dot(x, cy, 2.5, c);
    }
}

/// Dots along an arc from the phone to the monitor; packets fly along it after the tap.
fn data_path(g: &Gfx, phone: Rect, monitor: Rect, p: Rect, t: f32) {
    let s = (phone.x + phone.w - 16.0, phone.y + 14.0);
    let e = (monitor.x + 22.0, monitor.y - 2.0);
    let c = ((s.0 + e.0) / 2.0, p.y + 2.0);
    let bezier = |u: f32| {
        let v = 1.0 - u;
        (v * v * s.0 + 2.0 * v * u * c.0 + u * u * e.0, v * v * s.1 + 2.0 * v * u * c.1 + u * u * e.1)
    };

    let flow = span(t, 4.1, 4.3, 5.3, 5.6);
    for i in 0..=18 {
        let (x, y) = bezier(i as f32 / 18.0);
        g.fade(0.35 + 0.65 * flow).dot(x, y, 1.1, mix(pal::TEXT3, pal::ACCENT, flow));
    }
    for j in 0..3 {
        let delay = j as f32 * 0.14;
        let u = ramp(t, 4.2 + delay, 4.9 + delay);
        if u > 0.0 && u < 1.0 {
            let (x, y) = bezier(ease_in_out(u));
            g.fade(0.25).dot(x, y, 7.0, pal::ACCENT);
            g.dot(x, y, 3.0, 0xC7CCF5);
        }
    }
}

fn draw_phone(g: &Gfx, f: &Fonts, phone: Rect, t: f32, trigger: Trigger) {
    // The phone jolts on each back tap.
    let jolt: f32 = taps(trigger)
        .iter()
        .map(|&at| {
            let d = t - at;
            if (0.0..0.16).contains(&d) {
                (d / 0.16 * std::f32::consts::PI).sin()
            } else {
                0.0
            }
        })
        .sum();
    let pg = g.shift(0.0, -2.0 * jolt);

    // Action button, on the left edge (drawn first so the body overlaps its inner half).
    if trigger == Trigger::ActionButton {
        let held = span(t, PRESS.0 - 0.08, PRESS.0, PRESS.1, PRESS.1 + 0.12);
        let button = Rect { x: phone.x - 3.0 + 1.5 * held, y: phone.y + 42.0, w: 6.0, h: 18.0 };
        pg.fill(button, 2.0, mix(pal::BORDER_STRONG, pal::ACCENT, held));
        // A finger presses it, and a glow builds while it's held.
        let (cx, cy) = (phone.x - 9.0, button.y + button.h / 2.0);
        if held > 0.0 {
            pg.fade(held * 0.35).dot(cx, cy, 8.0, pal::WHITE);
            let hold = ramp(t, PRESS.0, PRESS.1);
            pg.fade(held * 0.6).ring(phone.x, cy, 10.0 + 8.0 * hold, 1.5, pal::ACCENT);
        }
    }

    pg.fill(phone, 18.0, DEVICE);
    pg.stroke(phone, 18.0, pal::BORDER_STRONG);
    let screen = phone.inset(5.0);
    pg.fill(screen, 13.5, SCREEN);
    pg.fill(Rect { x: phone.x + phone.w / 2.0 - 14.0, y: phone.y + 11.0, w: 28.0, h: 8.0 }, 4.0, DEVICE);
    pg.text("Alex", &f.tiny_strong, screen.x, screen.y + 22.0, screen.w, pal::TEXT2, true);
    pg.fill(Rect { x: screen.x, y: screen.y + 38.0, w: screen.w, h: 1.0 }, 0.0, 0x1A1B1F);

    // Message bubble with the text being selected.
    let (tw, th) = g.measure(SAMPLE, &f.tiny);
    let bubble = Rect { x: screen.x + 7.0, y: screen.y + 74.0, w: tw + 16.0, h: th + 9.0 };
    pg.fill(bubble, 11.0, 0x2A2C31);
    // An earlier reply, so the thread looks like a real conversation.
    let reply = "On my way";
    let (rw, rh) = g.measure(reply, &f.tiny);
    let sent = Rect { x: screen.x + screen.w - rw - 16.0 - 7.0, y: bubble.y + bubble.h + 8.0, w: rw + 16.0, h: rh + 9.0 };
    pg.fill(sent, 11.0, IOS_BLUE);
    pg.text(reply, &f.tiny, sent.x + 8.0, sent.y + (sent.h - rh) / 2.0, rw + 2.0, pal::WHITE, false);
    let (text_x, text_y) = (bubble.x + 8.0, bubble.y + (bubble.h - th) / 2.0);
    let sel_alpha = ramp(t, 0.45, 0.6) * (1.0 - ramp(t, 2.0, 2.25));
    if sel_alpha > 0.0 {
        let sel_w = (tw + 2.0) * ease_out_cubic(ramp(t, 0.5, 1.1));
        let sg = pg.fade(sel_alpha);
        sg.fade(0.55).fill(Rect { x: text_x - 1.0, y: text_y, w: sel_w, h: th }, 2.0, pal::ACCENT);
        sg.dot(text_x - 1.0, text_y - 1.5, 2.2, pal::ACCENT);
        sg.dot(text_x - 1.0 + sel_w, text_y + th + 1.5, 2.2, pal::ACCENT);
    }
    pg.text(SAMPLE, &f.tiny, text_x, text_y, tw + 2.0, pal::TEXT, false);

    // The iOS "Copy" menu pops up and gets tapped.
    let menu_in = ramp(t, 1.15, 1.35);
    let menu_out = ramp(t, 1.75, 1.9);
    if menu_in > 0.0 && menu_out < 1.0 {
        let menu = Rect { x: bubble.x + bubble.w / 2.0 - 20.0, y: bubble.y - 24.0, w: 40.0, h: 19.0 };
        let mg = pg.fade(menu_in * (1.0 - menu_out));
        let pressed = span(t, 1.48, 1.52, 1.62, 1.72);
        mg.fill(scaled(menu, 0.6 + 0.4 * ease_out_back(menu_in)), 6.0, mix(0x3A3C42, 0x55585F, pressed));
        let (_, mh) = g.measure("Copy", &f.tiny_strong);
        mg.fade(ramp(menu_in, 0.4, 1.0))
            .text("Copy", &f.tiny_strong, menu.x, menu.y + (menu.h - mh) / 2.0, menu.w, pal::TEXT, true);
        touch(&pg, menu.x + menu.w / 2.0, menu.y + menu.h / 2.0, t, 1.5);
    }

    // First-run permission prompt; tapping "Always Allow" means it never shows again.
    let alert_in = ramp(t, 2.95, 3.15);
    let alert_out = ramp(t, 3.95, 4.1);
    if alert_in > 0.0 && alert_out < 1.0 {
        let a = alert_in * (1.0 - alert_out);
        pg.fade(a * 0.55).fill(screen, 13.5, 0x000000);
        let title = "Allow ClipboardSync to connect?";
        let inner_w = screen.w - 16.0;
        let title_h = g.measure_wrapped(title, &f.micro_strong, inner_w);
        let row = 15.0;
        let alert = Rect { x: screen.x + 5.0, y: screen.y + 46.0, w: screen.w - 10.0, h: 8.0 + title_h + 8.0 + row * 3.0 };
        let ag = pg.fade(a);
        ag.fill(scaled(alert, 0.85 + 0.15 * ease_out_back(alert_in)), 9.0, 0x2C2E33);
        let cg = ag.fade(ramp(alert_in, 0.5, 1.0));
        cg.text(title, &f.micro_strong, alert.x + 3.0, alert.y + 8.0, inner_w, pal::TEXT, true);
        let rows_y = alert.y + 8.0 + title_h + 8.0;
        for (i, label) in ["Allow Once", "Always Allow", "Don't Allow"].into_iter().enumerate() {
            let ry = rows_y + row * i as f32;
            cg.fill(Rect { x: alert.x, y: ry, w: alert.w, h: 1.0 }, 0.0, 0x3A3C42);
            let is_target = i == 1;
            if is_target {
                let pressed = span(t, 3.7, 3.74, 3.86, 3.95);
                cg.fade(pressed).fill(Rect { x: alert.x, y: ry + 1.0, w: alert.w, h: row - 1.0 }, 0.0, 0x3E4047);
            }
            let font = if is_target { &f.micro_strong } else { &f.micro };
            let (_, lh) = g.measure(label, font);
            cg.text(label, font, alert.x, ry + (row - lh) / 2.0, alert.w, IOS_BLUE, true);
        }
        touch(&pg, alert.x + alert.w / 2.0, rows_y + row * 1.5, t, 3.75);
    }
}

fn draw_monitor(g: &Gfx, f: &Fonts, monitor: Rect, t: f32) {
    // Glow as the packets land.
    let arrive = span(t, 4.95, 5.05, 5.1, 5.6);
    if arrive > 0.0 {
        g.fade(arrive * 0.7).stroke(monitor.inset(-3.0), 12.0, pal::ACCENT);
    }
    g.fill(monitor, 9.0, DEVICE);
    g.stroke(monitor, 9.0, pal::BORDER_STRONG);
    let scr = monitor.inset(5.0);
    g.fill(scr, 5.0, SCREEN);
    let mid = monitor.x + monitor.w / 2.0;
    g.fill(Rect { x: mid - 8.0, y: monitor.y + monitor.h, w: 16.0, h: 12.0 }, 0.0, DEVICE);
    g.fill(Rect { x: mid - 32.0, y: monitor.y + monitor.h + 12.0, w: 64.0, h: 5.0 }, 2.5, 0x26282D);

    // A text editor window.
    for i in 0..3 {
        g.dot(scr.x + 8.0 + i as f32 * 7.0, scr.y + 8.0, 2.0, 0x2E3035);
    }
    g.fill(Rect { x: scr.x, y: scr.y + 15.0, w: scr.w, h: 1.0 }, 0.0, 0x1A1B1F);
    for (y, w) in [(24.0, 84.0), (34.0, 112.0), (44.0, 64.0)] {
        g.fill(Rect { x: scr.x + 9.0, y: scr.y + y, w, h: 4.0 }, 2.0, LINE);
    }

    // The pasted text pops in at the caret, with a brief highlight.
    let (tw, th) = g.measure(SAMPLE, &f.tiny);
    let line_y = scr.y + 54.0;
    let tx = scr.x + 9.0;
    let paste = ramp(t, 6.15, 6.35);
    let paste_out = ramp(t, 8.6, 9.0);
    if paste > 0.0 && paste_out < 1.0 {
        let pg = g.fade(paste * (1.0 - paste_out)).shift(0.0, 4.0 * (1.0 - ease_out_cubic(paste)));
        let highlight = 1.0 - ramp(t, 6.35, 7.2);
        pg.fade(0.45 * highlight).fill(Rect { x: tx - 2.0, y: line_y - 1.0, w: tw + 4.0, h: th + 2.0 }, 3.0, pal::ACCENT);
        pg.text(SAMPLE, &f.tiny, tx, line_y, tw + 2.0, pal::TEXT, false);
    }
    let caret_x = if paste > 0.5 && paste_out < 0.5 { tx + tw + 2.0 } else { tx };
    if (t * 1.6).fract() < 0.55 {
        g.fill(Rect { x: caret_x, y: line_y, w: 1.2, h: th }, 0.0, pal::ACCENT);
    }

    // "Copied to clipboard" toast when the packets land.
    let toast = span(t, 5.05, 5.25, 5.95, 6.15);
    if toast > 0.0 {
        let tg = g.fade(toast).shift(0.0, 4.0 * (1.0 - ease_out_cubic(ramp(t, 5.05, 5.25))));
        let label = "Copied to clipboard";
        let (lw, lh) = g.measure(label, &f.micro_strong);
        let r = Rect { x: scr.x + scr.w - lw - 32.0, y: scr.y + scr.h - 23.0, w: lw + 26.0, h: 17.0 };
        tg.fill(r, 8.5, LINE);
        tg.stroke(r, 8.5, pal::BORDER_STRONG);
        tg.dot(r.x + 9.0, r.y + 8.5, 3.0, pal::GREEN);
        tg.text(label, &f.micro_strong, r.x + 16.0, r.y + (17.0 - lh) / 2.0, lw + 2.0, pal::TEXT, false);
    }

    // Ctrl + V keycaps under the monitor.
    let keys = span(t, 5.65, 5.8, 7.9, 8.2);
    if keys > 0.0 {
        let press = span(t, 6.0, 6.06, 6.2, 6.3);
        let ky = monitor.y + monitor.h + 26.0;
        let ctrl = Rect { x: mid - 27.0, y: ky, w: 32.0, h: 18.0 };
        let v = Rect { x: ctrl.x + 36.0, y: ky, w: 18.0, h: 18.0 };
        let kg = g.fade(keys).shift(0.0, 1.5 * press);
        for (r, label) in [(ctrl, "Ctrl"), (v, "V")] {
            kg.fill(r, 4.0, mix(LINE, pal::ACCENT, press));
            kg.stroke(r, 4.0, mix(0x3A3D44, pal::ACCENT, press));
            let (_, lh) = g.measure(label, &f.micro_strong);
            kg.text(label, &f.micro_strong, r.x, r.y + (r.h - lh) / 2.0 - 0.5, r.w, pal::TEXT, true);
        }
    }
}
