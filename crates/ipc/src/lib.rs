//! F00 protocol primitives, bounded framing and Linux-only diagnostic IPC.
pub mod browser;
pub mod control;
pub mod delegation;
pub mod frame;
#[cfg(target_os = "linux")]
pub mod linux;
pub mod claude_runtime;
pub mod product_credentials;
pub mod connector_consent;
pub mod history;
pub mod provider_runtime;
pub mod provider_auth;

use ai_domain::{OwnerId, RunEvent, RunId, Version};
use std::{error::Error, fmt};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProtocolError {
    IncompatibleMajor,
    WrongStream,
    WrongVersion,
    Replay,
    Gap { expected: u64, received: u64 },
    SequenceExhausted,
}

impl fmt::Display for ProtocolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::IncompatibleMajor => f.write_str("incompatible protocol major"),
            Self::WrongStream => f.write_str("event belongs to another stream"),
            Self::WrongVersion => f.write_str("event version differs from negotiated version"),
            Self::Replay => f.write_str("event already consumed; resync if necessary"),
            Self::Gap { expected, received } => {
                write!(f, "event gap: expected {expected}, received {received}")
            }
            Self::SequenceExhausted => f.write_str("event sequence exhausted"),
        }
    }
}

impl Error for ProtocolError {}

/// Compatibility only; this does not authenticate a peer.
/// Minor versions are negotiable only within an explicitly compatible major.
pub fn negotiate(local: Version, peer: Version) -> Result<Version, ProtocolError> {
    if local.major() != peer.major() {
        return Err(ProtocolError::IncompatibleMajor);
    }
    if local.minor() <= peer.minor() {
        Ok(local)
    } else {
        Ok(peer)
    }
}

/// Tracks one run and owner. Persist the cursor only after committing its event.
/// An authenticated, authorized replay source is required in F01/F01c.
#[derive(Debug)]
pub struct Cursor {
    run: RunId,
    owner: OwnerId,
    version: Version,
    last: u64,
}

impl Cursor {
    pub fn resume(run: RunId, owner: OwnerId, version: Version, last: u64) -> Self {
        Self {
            run,
            owner,
            version,
            last,
        }
    }

    pub fn last(&self) -> u64 {
        self.last
    }

    pub fn accept(&mut self, event: &RunEvent) -> Result<(), ProtocolError> {
        if event.run() != &self.run || event.owner() != &self.owner {
            return Err(ProtocolError::WrongStream);
        }
        if event.version() != self.version {
            return Err(ProtocolError::WrongVersion);
        }
        let expected = self
            .last
            .checked_add(1)
            .ok_or(ProtocolError::SequenceExhausted)?;
        if event.sequence() < expected {
            return Err(ProtocolError::Replay);
        }
        if event.sequence() != expected {
            return Err(ProtocolError::Gap {
                expected,
                received: event.sequence(),
            });
        }
        self.last = expected;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ai_domain::{ContractError, CorrelationId, Origin, RunEventInput, RunState};

    fn event(
        run: &str,
        owner: &str,
        sequence: u64,
        version: Version,
    ) -> Result<RunEvent, ContractError> {
        RunEvent::new(RunEventInput {
            run: RunId::parse(run)?,
            owner: OwnerId::parse(owner)?,
            correlation: CorrelationId::parse("corr")?,
            version,
            sequence,
            created_ms: 0,
            timestamp_ms: 0,
            origin: Origin::Local,
            state: RunState::Queued,
        })
    }

    #[test]
    fn incompatible_major_and_minor_negotiation() -> Result<(), ContractError> {
        assert_eq!(
            negotiate(Version::V1, Version::new(2, 0)?),
            Err(ProtocolError::IncompatibleMajor)
        );
        assert_eq!(
            negotiate(Version::new(1, 4)?, Version::new(1, 2)?),
            Ok(Version::new(1, 2)?)
        );
        Ok(())
    }

    #[test]
    fn resume_rejects_replay_gap_cross_owner_and_version() -> Result<(), ContractError> {
        let mut cursor = Cursor::resume(RunId::parse("r")?, OwnerId::parse("o")?, Version::V1, 3);
        assert_eq!(
            cursor.accept(&event("r", "o", 3, Version::V1)?),
            Err(ProtocolError::Replay)
        );
        assert_eq!(
            cursor.accept(&event("r", "o", 5, Version::V1)?),
            Err(ProtocolError::Gap {
                expected: 4,
                received: 5
            })
        );
        assert_eq!(
            cursor.accept(&event("r", "other", 4, Version::V1)?),
            Err(ProtocolError::WrongStream)
        );
        assert_eq!(
            cursor.accept(&event("other", "o", 4, Version::V1)?),
            Err(ProtocolError::WrongStream)
        );
        assert_eq!(
            cursor.accept(&event("r", "o", 4, Version::new(1, 1)?)?),
            Err(ProtocolError::WrongVersion)
        );
        assert_eq!(cursor.last(), 3);
        assert_eq!(cursor.accept(&event("r", "o", 4, Version::V1)?), Ok(()));
        assert_eq!(cursor.last(), 4);
        Ok(())
    }

    #[test]
    fn sequence_does_not_wrap() -> Result<(), ContractError> {
        let mut cursor = Cursor::resume(
            RunId::parse("r")?,
            OwnerId::parse("o")?,
            Version::V1,
            u64::MAX,
        );
        assert_eq!(
            cursor.accept(&event("r", "o", 1, Version::V1)?),
            Err(ProtocolError::SequenceExhausted)
        );
        Ok(())
    }
}
