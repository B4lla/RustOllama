//! Strict repeating-layer placement gate for pinned local and RPC lab profiles.
use std::io;

pub const UPSTREAM_COMMIT: &str = "1579b02545274244eb159d204218d8dfab37baf0";
pub const MAX_LAYERS: u16 = 1024;
pub const PREFIX: &str = "load_tensors: layer ";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Observed {
    pub local_layers: u16,
    pub remote_layers: u16,
    /// Output head is excluded from repeating-layer counts.
    pub output_device: String,
}

pub struct Trace {
    local: String,
    remote: String,
    blocks: u16,
    local_blocks: u16,
    next: u16,
    finished: bool,
    exact_output: bool,
}

fn invalid() -> io::Error {
    io::Error::other("runtime layer traces do not match the reviewed placement")
}

pub fn device_label(label: &str) -> bool {
    !label.is_empty()
        && label.len() <= 32
        && label
            .bytes()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic())
        && label
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
}

impl Trace {
    pub fn new(local: &str, remote: &str, blocks: u16, local_blocks: u16) -> io::Result<Self> {
        if !device_label(local)
            || !device_label(remote)
            || local == remote
            || blocks > MAX_LAYERS
            || local_blocks == 0
            || local_blocks >= blocks
        {
            return Err(invalid());
        }
        Ok(Self {
            local: local.to_owned(),
            remote: remote.to_owned(),
            blocks,
            local_blocks,
            next: 0,
            finished: false,
            exact_output: false,
        })
    }

    pub fn for_single_device(device: &str, blocks: u16) -> io::Result<Self> {
        if !device_label(device) || blocks == 0 || blocks > MAX_LAYERS {
            return Err(invalid());
        }
        Ok(Self {
            local: device.to_owned(),
            remote: device.to_owned(),
            blocks,
            local_blocks: blocks,
            next: 0,
            finished: false,
            exact_output: true,
        })
    }

    pub fn observe(&mut self, line: &[u8]) -> io::Result<Option<Observed>> {
        if !line.starts_with(PREFIX.as_bytes()) {
            return Ok(None);
        }
        if self.finished {
            return Err(invalid());
        }
        let line = std::str::from_utf8(line).map_err(|_| invalid())?;
        let (index, label) = line
            .strip_prefix(PREFIX)
            .ok_or_else(invalid)?
            .split_once(" assigned to device ")
            .ok_or_else(invalid)?;
        let (device, swa) = label.split_once(", is_swa = ").ok_or_else(invalid)?;
        let index = index.trim();
        if index.is_empty()
            || !index.bytes().all(|b| b.is_ascii_digit())
            || index.parse::<u16>().ok() != Some(self.next)
            || !matches!(swa.trim_end_matches('\r'), "0" | "1")
        {
            return Err(invalid());
        }
        if self.next == self.blocks {
            if device != self.local
                && (self.exact_output || (device != self.remote && device != "CPU"))
            {
                return Err(invalid());
            }
            self.finished = true;
            return Ok(Some(Observed {
                local_layers: self.local_blocks,
                remote_layers: self.blocks - self.local_blocks,
                output_device: device.to_owned(),
            }));
        }
        let expected = if self.next < self.local_blocks {
            &self.local
        } else {
            &self.remote
        };
        if device != expected {
            return Err(invalid());
        }
        self.next += 1;
        Ok(None)
    }
}
