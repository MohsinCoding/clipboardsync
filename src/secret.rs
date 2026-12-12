//! The pairing token: a random secret the shortcut sends with every upload, so nobody else on
//! the same Wi-Fi can put things on your clipboard. It travels to the phone inside the step 2 QR
//! code and is stored in %APPDATA%\ClipboardSync\token.

use std::hash::{BuildHasher, Hasher};
use windows::Win32::Security::Cryptography::{BCryptGenRandom, BCRYPT_USE_SYSTEM_PREFERRED_RNG};

const ALPHABET: &[u8] = b"abcdefghjkmnpqrstuvwxyz23456789"; // URL-safe, no look-alikes
const LENGTH: usize = 20; // ~99 bits

pub fn load_or_create() -> String {
    let path = std::env::var_os("APPDATA").map(|d| std::path::PathBuf::from(d).join("ClipboardSync").join("token"));
    if let Some(existing) = path.as_ref().and_then(|p| std::fs::read_to_string(p).ok()) {
        let existing = existing.trim();
        if existing.len() >= 16 && existing.bytes().all(|b| ALPHABET.contains(&b)) {
            return existing.to_owned();
        }
    }
    let token = generate();
    if let Some(path) = path {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(path, &token);
    }
    token
}

fn generate() -> String {
    let mut token = String::with_capacity(LENGTH);
    while token.len() < LENGTH {
        for b in random_bytes() {
            // Rejection sampling keeps every character equally likely.
            if (b as usize) < ALPHABET.len() * (256 / ALPHABET.len()) && token.len() < LENGTH {
                token.push(ALPHABET[b as usize % ALPHABET.len()] as char);
            }
        }
    }
    token
}

fn random_bytes() -> [u8; 32] {
    let mut bytes = [0u8; 32];
    if unsafe { BCryptGenRandom(None, &mut bytes, BCRYPT_USE_SYSTEM_PREFERRED_RNG) }.is_ok() {
        return bytes;
    }
    // Fallback: std's per-process random hash keys (also OS-seeded).
    for chunk in bytes.chunks_mut(8) {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u64(std::process::id() as u64);
        chunk.copy_from_slice(&h.finish().to_le_bytes()[..chunk.len()]);
    }
    bytes
}
