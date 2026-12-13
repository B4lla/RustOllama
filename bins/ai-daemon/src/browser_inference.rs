//! Browser lease and resident inference lifecycle kept together.
//! The caller supplies the actual OS-authenticated UID, monotonic clock,
//! journal, pinned tokenizer and runtime supervisor. No provider fallback.
use crate::browser_host::{BrowserHost, ModelLease, SessionHandle};
use ai_agent_core::driver::Driver;
use ai_agent_core::journal::JournalSink;
use ai_agent_core::prompt::{ContextInput, Tokenizer};
mod admission;
use admission::{BrowserSelection, enqueue_browser};
use ai_agent_core::resident::{Error as ResidentError, ResidentTurn, State};
use ai_persistence::Instance;
use ai_runtime::resident::{Pool, Request};
use std::io;

#[derive(Debug)]
pub enum Error {
    Host(io::Error),
    Resident(ResidentError),
    StillActive,
}
impl From<io::Error> for Error {
    fn from(value: io::Error) -> Self {
        Self::Host(value)
    }
}
impl From<ResidentError> for Error {
    fn from(value: ResidentError) -> Self {
        Self::Resident(value)
    }
}

/// Own both handles until confirmed completion. Dropping this value is NOT
/// completion: the registry remains frozen and the pool owns its reservation.
pub struct BrowserInference {
    uid: u32,
    lease: ModelLease,
    turn: ResidentTurn,
}
impl BrowserInference {
    #[allow(clippy::too_many_arguments)]
    pub async fn enqueue<S: JournalSink>(
        host: &mut BrowserHost,
        db: &Instance,
        uid: u32,
        handle: SessionHandle,
        driver: &mut Driver<S>,
        pool: &mut Pool,
        now: u64,
        origin_ms: u64,
        input: ContextInput,
        tokenizer: &mut impl Tokenizer,
        snapshot: [u8; 32],
        ids: &[String],
        effective: [u8; 32],
        admission: Request,
    ) -> Result<Self, Error> {
        let lease = host.begin_model(db, uid, handle, now).await?;
        let result = match host.model_context(db, uid, &lease, now).await {
            Ok(context) => enqueue_browser(
                driver,
                pool,
                now,
                origin_ms,
                input,
                tokenizer,
                BrowserSelection {
                    context,
                    snapshot,
                    ids,
                },
                effective,
                admission,
            )
            .map_err(Error::Resident),
            Err(error) => Err(Error::Host(error)),
        };
        match result {
            Ok(turn) => Ok(Self { uid, lease, turn }),
            Err(error) => {
                // No successful pool admission has been returned; there is
                // no resident turn to stop. Failed admission interrupts F06.
                host.finish_model(&lease, now)?;
                Err(error)
            }
        }
    }

    pub fn request_id(&self) -> u64 {
        self.turn.request_id()
    }
    pub fn state(&self) -> &State {
        self.turn.state()
    }

    /// External supervisor routes dispatch/readiness/send/abort to the same
    /// resident turn. Before starting I/O it must recheck the catalog using
    /// recheck, and supply its live/cancel signal during streaming.
    pub async fn recheck(&self, host: &mut BrowserHost, db: &Instance, now: u64) -> bool {
        host.model_live(db, self.uid, &self.lease, now).await
    }

    pub fn resident_mut(&mut self) -> &mut ResidentTurn {
        &mut self.turn
    }

    /// No release for Queued, Starting, Streaming, Drained or Stopping.
    /// After cancellation the supervisor must have acknowledged physical
    /// process exit to the pool before confirm_stopped can succeed.
    pub fn release(&mut self, host: &mut BrowserHost, pool: &Pool, now: u64) -> Result<(), Error> {
        if matches!(self.turn.state(), State::Stopping(_)) {
            self.turn.confirm_stopped(pool)?;
        }
        if self.turn.state() != &State::Finished {
            return Err(Error::StillActive);
        }
        host.finish_model(&self.lease, now)?;
        Ok(())
    }
}
