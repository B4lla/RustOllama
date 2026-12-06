//! F00: contracts without I/O, credentials, or runtime dependencies.
pub mod lifecycle;
pub mod product;

use std::{error::Error, fmt, marker::PhantomData};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContractError {
    InvalidId,
    InvalidVersion,
    InvalidSequence,
    InvalidTimestamp,
}

impl fmt::Display for ContractError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidId => "invalid opaque identifier",
            Self::InvalidVersion => "invalid contract version",
            Self::InvalidSequence => "invalid event sequence",
            Self::InvalidTimestamp => "event predates creation",
        })
    }
}

impl Error for ContractError {}

/// The textual format is a provisional internal contract, not an auth token.
/// Marker types prevent accidental substitution of unrelated IDs.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Id<K> {
    value: String,
    kind: PhantomData<K>,
}

impl<K> Id<K> {
    pub fn parse(value: &str) -> Result<Self, ContractError> {
        if value.is_empty()
            || value.len() > 128
            || !value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return Err(ContractError::InvalidId);
        }
        Ok(Self {
            value: value.to_owned(),
            kind: PhantomData,
        })
    }

    pub fn as_str(&self) -> &str {
        &self.value
    }
}

macro_rules! id_kind {
    ($kind:ident, $alias:ident) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum $kind {}
        pub type $alias = Id<$kind>;
    };
}

id_kind!(Workspace, WorkspaceId);
id_kind!(Project, ProjectId);
id_kind!(Conversation, ConversationId);
id_kind!(Message, MessageId);
id_kind!(Run, RunId);
id_kind!(Owner, OwnerId);
id_kind!(Correlation, CorrelationId);
id_kind!(Evidence, EvidenceId);
id_kind!(Client, ClientId);
id_kind!(Job, JobId);
id_kind!(Session, SessionId);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Version {
    major: u16,
    minor: u16,
}

impl Version {
    pub const V1: Self = Self { major: 1, minor: 0 };

    pub fn new(major: u16, minor: u16) -> Result<Self, ContractError> {
        if major == 0 {
            return Err(ContractError::InvalidVersion);
        }
        Ok(Self { major, minor })
    }

    pub const fn major(self) -> u16 {
        self.major
    }

    pub const fn minor(self) -> u16 {
        self.minor
    }
}

/// Unknown is distinct from verified lack of support.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Support {
    Unknown,
    Unsupported,
    Supported,
}

/// Evidence IDs refer to redacted records, never raw credentials or payloads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Observation<T> {
    Unknown,
    NotApplicable,
    Estimated { value: T, method: EvidenceId },
    Measured { value: T, evidence: EvidenceId },
    Reported { value: T, evidence: EvidenceId },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    Local,
    RemoteNode,
    ExternalProvider,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunState {
    Queued,
    Preparing,
    Model,
    ToolRequest,
    Approval,
    RunningTool,
    Completed,
    Failed,
    Cancelled,
    Interrupted,
}

/// No arbitrary text or secret-bearing fields in the initial event metadata.
/// Timestamps are Unix milliseconds; the producer supplies them explicitly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunEvent {
    run: RunId,
    owner: OwnerId,
    correlation: CorrelationId,
    version: Version,
    sequence: u64,
    created_ms: u64,
    timestamp_ms: u64,
    origin: Origin,
    state: RunState,
}

/// Named parameters prevent swapping timestamps or identity fields at call sites.
pub struct RunEventInput {
    pub run: RunId,
    pub owner: OwnerId,
    pub correlation: CorrelationId,
    pub version: Version,
    pub sequence: u64,
    pub created_ms: u64,
    pub timestamp_ms: u64,
    pub origin: Origin,
    pub state: RunState,
}

impl RunEvent {
    pub fn new(input: RunEventInput) -> Result<Self, ContractError> {
        if input.sequence == 0 {
            return Err(ContractError::InvalidSequence);
        }
        if input.timestamp_ms < input.created_ms {
            return Err(ContractError::InvalidTimestamp);
        }
        Ok(Self {
            run: input.run,
            owner: input.owner,
            correlation: input.correlation,
            version: input.version,
            sequence: input.sequence,
            created_ms: input.created_ms,
            timestamp_ms: input.timestamp_ms,
            origin: input.origin,
            state: input.state,
        })
    }

    pub fn run(&self) -> &RunId {
        &self.run
    }

    pub fn owner(&self) -> &OwnerId {
        &self.owner
    }

    pub fn correlation(&self) -> &CorrelationId {
        &self.correlation
    }

    pub fn version(&self) -> Version {
        self.version
    }

    pub fn sequence(&self) -> u64 {
        self.sequence
    }

    pub fn created_ms(&self) -> u64 {
        self.created_ms
    }

    pub fn timestamp_ms(&self) -> u64 {
        self.timestamp_ms
    }

    pub fn origin(&self) -> Origin {
        self.origin
    }

    pub fn state(&self) -> RunState {
        self.state
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_reject_paths_and_controls() {
        for invalid in ["", "../root", "a/b", "a\\b", "x\n", "é", "a b"] {
            assert_eq!(RunId::parse(invalid), Err(ContractError::InvalidId));
        }
        assert!(RunId::parse(&"a".repeat(128)).is_ok());
        assert!(RunId::parse(&"a".repeat(129)).is_err());
        assert!(RunId::parse("run_01-A").is_ok());
    }

    #[test]
    fn version_zero_is_invalid() {
        assert_eq!(Version::new(0, 1), Err(ContractError::InvalidVersion));
    }

    fn event_input(sequence: u64, timestamp_ms: u64) -> Result<RunEventInput, ContractError> {
        Ok(RunEventInput {
            run: RunId::parse("run-1")?,
            owner: OwnerId::parse("owner-1")?,
            correlation: CorrelationId::parse("corr-1")?,
            version: Version::V1,
            sequence,
            created_ms: 100,
            timestamp_ms,
            origin: Origin::Local,
            state: RunState::Queued,
        })
    }

    #[test]
    fn event_validation() -> Result<(), ContractError> {
        assert_eq!(
            RunEvent::new(event_input(0, 100)?),
            Err(ContractError::InvalidSequence)
        );
        assert_eq!(
            RunEvent::new(event_input(1, 99)?),
            Err(ContractError::InvalidTimestamp)
        );
        let event = RunEvent::new(event_input(1, 101)?)?;
        assert_eq!(event.sequence(), 1);
        assert_eq!(event.run().as_str(), "run-1");
        assert_eq!(event.timestamp_ms(), 101);
        Ok(())
    }

    #[test]
    fn no_data_is_not_zero() -> Result<(), ContractError> {
        assert_ne!(
            Observation::<u64>::Unknown,
            Observation::Measured {
                value: 0,
                evidence: EvidenceId::parse("sample-1")?,
            }
        );
        assert_ne!(Support::Unknown, Support::Unsupported);
        Ok(())
    }
}
