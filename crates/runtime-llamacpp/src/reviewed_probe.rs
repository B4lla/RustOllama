//! Shared private placement and bounded output of the opt-in lab runners.
use super::failure;
use ai_runtime_llamacpp::rpc_layer_trace::{self, Observed, Trace};
use sha2::{Digest, Sha256};
use std::io::{self, Write};
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    sync::oneshot,
};

pub const MAX_OUTPUT: usize = 1024 * 1024;
const MAX_START_TRACE: u64 = 16 << 20;

pub struct Capped(pub Vec<u8>);
impl Write for Capped {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if data.len() > MAX_OUTPUT.saturating_sub(self.0.len()) {
            return Err(failure("generated output exceeded laboratory byte limit"));
        }
        self.0.extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct TextSummary {
    pub hash: [u8; 32],
    pub prompt_tokens: Option<u64>,
    pub completion_tokens: Option<u64>,
}

#[cfg(feature = "arc-lab")]
impl TextSummary {
    pub fn is_empty(&self) -> bool {
        self.hash == <[u8; 32]>::from(Sha256::digest([]))
    }
}

pub fn summarize(bytes: &[u8]) -> io::Result<TextSummary> {
    let mut hash = Sha256::new();
    let mut prompt_tokens = None;
    let mut completion_tokens = None;
    for line in bytes
        .split(|&byte| byte == b'\n')
        .filter(|line| !line.is_empty())
    {
        let row: serde_json::Value =
            serde_json::from_slice(line).map_err(|_| failure("invalid local stream evidence"))?;
        match row["type"].as_str() {
            Some("text") => {
                let content = row["content"]
                    .as_str()
                    .ok_or_else(|| failure("invalid text event"))?;
                hash.update(content.as_bytes());
            }
            Some("usage") => {
                prompt_tokens = row["usage"]["prompt_tokens"].as_u64();
                completion_tokens = row["usage"]["completion_tokens"].as_u64();
            }
            Some("finish" | "done") => {}
            _ => return Err(failure("unknown local stream event")),
        }
    }
    Ok(TextSummary {
        hash: hash.finalize().into(),
        prompt_tokens,
        completion_tokens,
    })
}
pub async fn collect(
    mut logs: impl AsyncRead + Unpin,
    mut trace: Trace,
    tx: oneshot::Sender<Observed>,
) -> io::Result<()> {
    let mut tx = Some(tx);
    let mut bytes = [0; 4096];
    let mut line = Vec::new();
    let mut clipped = false;
    let mut total = 0u64;
    loop {
        let n = logs.read(&mut bytes).await?;
        if n == 0 {
            break;
        }
        if tx.is_some() {
            total += n as u64;
            if total > MAX_START_TRACE {
                return Err(failure("placement trace exceeded startup limit"));
            }
        }
        for &byte in &bytes[..n] {
            if byte == b'\n' {
                if clipped && line.starts_with(rpc_layer_trace::PREFIX.as_bytes()) {
                    return Err(failure("oversized layer-placement trace"));
                }
                if !clipped {
                    if let Some(view) = trace.observe(&line)? {
                        if let Some(tx) = tx.take() {
                            let _ = tx.send(view);
                        }
                    }
                }
                line.clear();
                clipped = false;
            } else if line.len() < 4096 {
                line.push(byte);
            } else {
                clipped = true;
            }
        }
    }
    if tx.is_some() || line.starts_with(rpc_layer_trace::PREFIX.as_bytes()) {
        return Err(failure("incomplete layer-placement trace"));
    }
    Ok(())
}
