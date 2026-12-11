//! Incremental framing of stdout from the existing trusted llama-probe.
//! Caller owns the child, deadlines, cancellation, and confirmed exit status.
//! No process launch: F01/F02 product gates remain open.
use crate::driver::{Driver, DriverError, MAX_CHAT_LINE, Mode, ModelBinding, Phase};
use crate::journal::JournalSink;
use ai_domain::RunState;

const MAX_STREAM_BYTES: usize = 16 * 1024 * 1024;
const MAX_LINES: usize = 8192;

#[derive(Debug)]
pub enum TransportError {
    Driver(DriverError),
    State,
    Capacity,
    Truncated,
}
impl From<DriverError> for TransportError {
    fn from(value: DriverError) -> Self {
        Self::Driver(value)
    }
}
type Result<T> = std::result::Result<T, TransportError>;

/// Bind one framer to exactly one active chat turn. Feed actual pipe chunks,
/// never stderr. No full transcript buffering; only the incomplete line.
pub struct ChatFramer {
    binding: ModelBinding,
    line: Vec<u8>,
    bytes: usize,
    lines: usize,
    closed: bool,
}
impl ChatFramer {
    pub fn new<S: JournalSink>(driver: &Driver<S>, binding: ModelBinding) -> Result<Self> {
        if driver.model_pin().mode != Mode::ChatOnly
            || driver.phase() != Phase::Generating
            || driver.stop_target() != Some(crate::driver::StopTarget::Model(binding.clone()))
        {
            return Err(TransportError::State);
        }
        Ok(Self {
            binding,
            line: Vec::new(),
            bytes: 0,
            lines: 0,
            closed: false,
        })
    }
    fn verify<S: JournalSink>(&self, driver: &Driver<S>) -> Result<()> {
        if self.closed
            || driver.phase() != Phase::Generating
            || driver.stop_target() != Some(crate::driver::StopTarget::Model(self.binding.clone()))
        {
            return Err(TransportError::State);
        }
        Ok(())
    }
    fn fail<S: JournalSink, T>(
        &mut self,
        driver: &mut Driver<S>,
        now: u64,
        error: TransportError,
    ) -> Result<T> {
        self.closed = true;
        self.line.clear();
        // Keep the result unknown; the caller must stop/reap its process.
        if !matches!(driver.phase(), Phase::Terminal(_) | Phase::StorageFailed) {
            driver.interrupt(now)?;
        }
        Err(error)
    }
    pub fn push<S: JournalSink>(
        &mut self,
        driver: &mut Driver<S>,
        now: u64,
        chunk: &[u8],
    ) -> Result<()> {
        self.verify(driver)?;
        driver.tick(now)?;
        if chunk.len() > MAX_STREAM_BYTES - self.bytes {
            return self.fail(driver, now, TransportError::Capacity);
        }
        self.bytes += chunk.len();
        for part in chunk.split_inclusive(|b| *b == b'\n') {
            let complete = part.last() == Some(&b'\n');
            let bytes = if complete {
                &part[..part.len() - 1]
            } else {
                part
            };
            if bytes.len() > MAX_CHAT_LINE - self.line.len() {
                return self.fail(driver, now, TransportError::Capacity);
            }
            self.line.extend_from_slice(bytes);
            if complete {
                if self.lines >= MAX_LINES {
                    return self.fail(driver, now, TransportError::Capacity);
                }
                self.lines += 1;
                if self.line.last() == Some(&b'\r') {
                    self.line.pop();
                }
                let result = driver.chat_line(now, &self.binding, &self.line);
                self.line.clear();
                if let Err(error) = result {
                    return self.fail(driver, now, error.into());
                }
            }
        }
        Ok(())
    }
    /// Only call after EOF and a confirmed direct-child exit. Partial final
    /// lines are never treated as complete protocol events.
    pub fn finish<S: JournalSink>(
        &mut self,
        driver: &mut Driver<S>,
        now: u64,
        success: bool,
    ) -> Result<()> {
        self.verify(driver)?;
        if !self.line.is_empty() {
            return self.fail(driver, now, TransportError::Truncated);
        }
        self.closed = true;
        driver.chat_exit(now, &self.binding, success)?;
        Ok(())
    }
    /// Transport read failure or lost child ownership. Never replay.
    pub fn lost<S: JournalSink>(&mut self, driver: &mut Driver<S>, now: u64) -> Result<()> {
        self.verify(driver)?;
        self.closed = true;
        self.line.clear();
        if driver.harness().state() != RunState::Interrupted {
            driver.interrupt(now)?;
        }
        Ok(())
    }
}
