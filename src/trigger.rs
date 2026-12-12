//! How the user runs the shortcut on their iPhone: Back Tap (double or triple) or the Action
//! button. The choice is part of the "Connect this PC" QR code, so the shortcut can open the
//! matching Settings page, and it's remembered in %APPDATA%\ClipboardSync\trigger.

use std::path::PathBuf;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Trigger {
    DoubleTap,
    TripleTap,
    ActionButton,
}

impl Trigger {
    pub const ALL: [Trigger; 3] = [Trigger::DoubleTap, Trigger::TripleTap, Trigger::ActionButton];

    /// Label on the step 2 picker.
    pub fn label(self) -> &'static str {
        match self {
            Trigger::DoubleTap => "Double tap",
            Trigger::TripleTap => "Triple tap",
            Trigger::ActionButton => "Action button",
        }
    }

    /// The Settings page the shortcut opens after saving the PC's address. These `prefs:` URLs
    /// are undocumented by Apple, so they may stop working in a future iOS.
    pub fn settings_url(self) -> &'static str {
        match self {
            Trigger::DoubleTap => "prefs:root=ACCESSIBILITY&path=TOUCH_REACHABILITY_TITLE/BackTap/DoubleTap",
            Trigger::TripleTap => "prefs:root=ACCESSIBILITY&path=TOUCH_REACHABILITY_TITLE/BackTap/TripleTap",
            Trigger::ActionButton => "prefs:root=ACTION_BUTTON",
        }
    }

    /// Fits "Copy on either device, then ___. It lands on the other one."
    pub fn action(self) -> &'static str {
        match self {
            Trigger::DoubleTap => "double-tap the back of your iPhone",
            Trigger::TripleTap => "triple-tap the back of your iPhone",
            Trigger::ActionButton => "press and hold your iPhone's Action button",
        }
    }

    /// Demo caption for the trigger step.
    pub fn caption(self) -> &'static str {
        match self {
            Trigger::DoubleTap => "Double-tap the back of your iPhone",
            Trigger::TripleTap => "Triple-tap the back of your iPhone",
            Trigger::ActionButton => "Press and hold the Action button",
        }
    }

    /// What's left to do in Settings once the shortcut has opened the right page.
    pub fn instruction(self, shortcut: &str) -> String {
        match self {
            Trigger::DoubleTap | Trigger::TripleTap => {
                format!("Scroll to the bottom and select \u{201C}{shortcut}\u{201D}")
            }
            Trigger::ActionButton => {
                format!("Swipe to Shortcut, then choose \u{201C}{shortcut}\u{201D}")
            }
        }
    }

    fn key(self) -> &'static str {
        match self {
            Trigger::DoubleTap => "double-tap",
            Trigger::TripleTap => "triple-tap",
            Trigger::ActionButton => "action-button",
        }
    }

    fn path() -> Option<PathBuf> {
        std::env::var_os("APPDATA").map(|d| PathBuf::from(d).join("ClipboardSync").join("trigger"))
    }

    pub fn load() -> Trigger {
        let saved = Self::path().and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
        Self::ALL.into_iter().find(|t| t.key() == saved.trim()).unwrap_or(Trigger::DoubleTap)
    }

    pub fn save(self) {
        if let Some(path) = Self::path() {
            if let Some(dir) = path.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let _ = std::fs::write(path, self.key());
        }
    }
}
