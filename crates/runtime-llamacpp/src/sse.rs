//! Strict subset of SSE for chat-only OpenAI-compatible streaming.
//! No tool calls, reasoning, images, or non-text generation are interpreted.
use crate::phase_timings::PhaseTimings;
use ai_runtime::{ReportedUsage, StreamEvent};
use serde_json::Value;
use std::io;

const MAX_FRAME: usize = 256 * 1024;
const MAX_STREAM: usize = 16 * 1024 * 1024;

fn invalid() -> io::Error {
    // Never echo model payloads into errors/logs.
    io::Error::new(
        io::ErrorKind::InvalidData,
        "invalid or unsupported chat stream",
    )
}

#[derive(Default)]
pub struct Decoder {
    line: Vec<u8>,
    data: Vec<u8>,
    has_data: bool,
    bytes: usize,
    finished: bool,
    done: bool,
    require_timings: bool,
    timings: Option<PhaseTimings>,
}

impl Decoder {
    pub fn with_pinned_timings() -> Self {
        Self {
            require_timings: true,
            ..Self::default()
        }
    }

    /// Call the consumer synchronously for backpressure, without accumulating the transcript.
    pub fn push(
        &mut self,
        bytes: &[u8],
        mut emit: impl FnMut(StreamEvent) -> io::Result<()>,
    ) -> io::Result<()> {
        self.bytes = self.bytes.checked_add(bytes.len()).ok_or_else(invalid)?;
        if self.bytes > MAX_STREAM {
            return Err(invalid());
        }
        for &byte in bytes {
            if byte == b'\n' {
                self.line_end(&mut emit)?;
            } else {
                if self.line.len() >= MAX_FRAME {
                    return Err(invalid());
                }
                self.line.push(byte);
            }
        }
        Ok(())
    }

    fn line_end(&mut self, emit: &mut impl FnMut(StreamEvent) -> io::Result<()>) -> io::Result<()> {
        if self.line.last() == Some(&b'\r') {
            self.line.pop();
        }
        if self.line.is_empty() {
            if self.has_data {
                self.dispatch(emit)?;
                self.data.clear();
                self.has_data = false;
            }
        } else if let Some(value) = self.line.strip_prefix(b"data:") {
            let value = value.strip_prefix(b" ").unwrap_or(value);
            let separator = if self.has_data { 1 } else { 0 };
            if self.data.len() + value.len() + separator > MAX_FRAME {
                return Err(invalid());
            }
            if self.has_data {
                self.data.push(b'\n');
            }
            self.data.extend_from_slice(value);
            self.has_data = true;
        } else if self.line.starts_with(b":") {
            // SSE keepalive, not a model event.
        } else {
            // Do not accept custom event types or unnegotiated fields in this probe.
            return Err(invalid());
        }
        self.line.clear();
        Ok(())
    }

    fn dispatch(&mut self, emit: &mut impl FnMut(StreamEvent) -> io::Result<()>) -> io::Result<()> {
        if self.done {
            return Err(invalid());
        }
        if self.data.as_slice() == b"[DONE]" {
            if !self.finished {
                return Err(invalid());
            }
            self.done = true;
            return emit(StreamEvent::Done);
        }
        let value: Value = serde_json::from_slice(&self.data).map_err(|_| invalid())?;
        if self.require_timings && self.timings.is_some() {
            return Err(invalid());
        }
        if value.get("error").is_some() {
            return Err(invalid());
        }
        let choices = value
            .get("choices")
            .and_then(Value::as_array)
            .ok_or_else(invalid)?;
        if choices.len() > 1 || (self.finished && !choices.is_empty()) {
            return Err(invalid());
        }
        if let Some(choice) = choices.first() {
            if choice.get("index").and_then(Value::as_u64) != Some(0) {
                return Err(invalid());
            }
            let delta = choice
                .get("delta")
                .and_then(Value::as_object)
                .ok_or_else(invalid)?;
            if delta
                .keys()
                .any(|k| !matches!(k.as_str(), "role" | "content"))
            {
                return Err(invalid());
            }
            if let Some(role) = delta.get("role") {
                if role.as_str() != Some("assistant") {
                    return Err(invalid());
                }
            }
            if let Some(content) = delta.get("content").filter(|v| !v.is_null()) {
                let content = content.as_str().ok_or_else(invalid)?;
                if !content.is_empty() {
                    emit(StreamEvent::Text {
                        content: content.to_owned(),
                    })?;
                }
            }
            if let Some(reason) = choice.get("finish_reason").filter(|v| !v.is_null()) {
                let reason = reason.as_str().ok_or_else(invalid)?;
                if !matches!(reason, "stop" | "length") {
                    return Err(invalid());
                }
                self.finished = true;
                emit(StreamEvent::Finish {
                    reason: reason.to_owned(),
                })?;
            }
        }
        let native_timings = value.get("timings").filter(|_| self.require_timings);
        if native_timings.is_some() && (!self.finished || !choices.is_empty()) {
            return Err(invalid());
        }
        if let Some(usage) = value.get("usage").filter(|v| !v.is_null()) {
            let usage = usage.as_object().ok_or_else(invalid)?;
            let count = |key| -> io::Result<Option<u64>> {
                usage
                    .get(key)
                    .filter(|v| !v.is_null())
                    .map(|v| v.as_u64().ok_or_else(invalid))
                    .transpose()
            };
            let usage = ReportedUsage {
                prompt_tokens: count("prompt_tokens")?,
                completion_tokens: count("completion_tokens")?,
                total_tokens: count("total_tokens")?,
            };
            if self.require_timings {
                if !self.finished || !choices.is_empty() {
                    return Err(invalid());
                }
                self.timings = Some(PhaseTimings::parse(
                    native_timings.ok_or_else(invalid)?,
                    usage,
                )?);
            }
            emit(StreamEvent::Usage { usage })?;
        } else if choices.is_empty() {
            return Err(invalid());
        }
        Ok(())
    }

    pub fn finish(self) -> io::Result<()> {
        self.validate_end()
    }

    pub fn finish_measured(self) -> io::Result<PhaseTimings> {
        self.validate_end()?;
        self.timings.ok_or_else(invalid)
    }

    fn validate_end(&self) -> io::Result<()> {
        if self.done
            && self.line.is_empty()
            && !self.has_data
            && (!self.require_timings || self.timings.is_some())
        {
            Ok(())
        } else {
            Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "incomplete chat stream",
            ))
        }
    }
}
