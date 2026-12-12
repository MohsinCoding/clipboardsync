//! Which way does a back-tap go? "Whoever copied something new is the sender."
//!
//! The PC knows exactly when you copy (Windows notifies us). The phone can't tell us *when* it
//! copied, but we remember what was last synced, so we know whether its clipboard is new:
//!
//!   only the phone has something new   → phone → PC
//!   only the PC has something new      → PC → phone
//!   both                               → PC if you copied on it within PC_RECENT, else phone
//!   neither                            → nothing to do
//!
//! All of this runs on the UI thread (it owns the clipboard), so plain thread-local state is fine.

use std::cell::RefCell;
use std::hash::{DefaultHasher, Hasher};
use std::time::{Duration, Instant};
use windows::Win32::System::DataExchange::GetClipboardSequenceNumber;

/// When both sides have something new, a PC copy this recent wins (copy on PC → pick up phone → tap).
const PC_RECENT: Duration = Duration::from_secs(90);

struct State {
    /// Fingerprint of the last thing synced in either direction.
    last_synced: Option<u64>,
    /// The PC clipboard's sequence number right after the last sync; any other value means
    /// someone copied something on the PC since.
    seq_after_sync: u32,
    /// When something other than us last changed the PC clipboard.
    pc_copied_at: Option<Instant>,
}

thread_local! {
    static STATE: RefCell<State> = const { RefCell::new(State { last_synced: None, seq_after_sync: 0, pc_copied_at: None }) };
}

pub enum Direction {
    PhoneToPc,
    /// `phone_new` says whether to fall back to phone → PC if the PC clipboard can't be sent
    /// (e.g. it holds files).
    PcToPhone { phone_new: bool },
    Nothing,
}

fn clipboard_seq() -> u32 {
    unsafe { GetClipboardSequenceNumber() }
}

/// Call at startup: whatever is on the PC clipboard now doesn't count as "new".
pub fn init() {
    STATE.with_borrow_mut(|s| s.seq_after_sync = clipboard_seq());
}

/// WM_CLIPBOARDUPDATE. Our own writes leave the sequence at `seq_after_sync`, so they're ignored.
pub fn pc_clipboard_changed() {
    let seq = clipboard_seq();
    STATE.with_borrow_mut(|s| {
        if seq != s.seq_after_sync {
            s.pc_copied_at = Some(Instant::now());
        }
    });
}

pub fn decide(phone_hash: Option<u64>) -> Direction {
    let seq = clipboard_seq();
    STATE.with_borrow(|s| {
        let phone_new = phone_hash.is_some() && phone_hash != s.last_synced;
        let pc_new = seq != s.seq_after_sync;
        let pc_recent = s.pc_copied_at.is_some_and(|t| t.elapsed() < PC_RECENT);
        if pc_new && (!phone_new || pc_recent) {
            Direction::PcToPhone { phone_new }
        } else if phone_new {
            Direction::PhoneToPc
        } else {
            Direction::Nothing
        }
    })
}

/// Record a completed sync: `hash` is what both sides now hold. Call after writing the phone's
/// clip to the PC clipboard, or after handing the PC's clip to the phone.
pub fn synced(hash: u64) {
    let seq = clipboard_seq();
    STATE.with_borrow_mut(|s| {
        s.last_synced = Some(hash);
        s.seq_after_sync = seq;
    });
}

pub fn hash_bytes(bytes: &[u8]) -> u64 {
    let mut h = DefaultHasher::new();
    h.write(bytes);
    h.finish()
}

/// Line endings differ between iOS (LF) and Windows (CRLF); they don't make text "new".
pub fn hash_text(text: &str) -> u64 {
    hash_bytes(text.replace("\r\n", "\n").replace('\r', "\n").as_bytes())
}
