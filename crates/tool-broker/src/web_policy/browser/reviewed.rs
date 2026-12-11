//! Shared, filesystem-free receipt review for CLI and native workbench hosts.
//! Only bounded, explicitly reviewed data. This module never confers network
//! authority, authenticates provenance, or performs an external effect.
pub mod receipt;
pub mod search;
pub mod workbench;
use std::io;

pub const MAX_RECEIPT_BYTES: usize = 4 * 1024 * 1024;

fn failure(message: &'static str) -> io::Error {
    io::Error::other(message)
}

fn sha(s: &str) -> io::Result<[u8; 32]> {
    if s.len() != 64
        || !s
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
    {
        return Err(failure("review requires lowercase SHA-256"));
    }
    let mut hash = [0; 32];
    for (i, b) in hash.iter_mut().enumerate() {
        *b = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16)
            .map_err(|_| failure("invalid reviewed digest"))?;
    }
    Ok(hash)
}
