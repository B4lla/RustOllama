//! Remote completion projection: finite host-generated metadata only.
//! No free-form output, headers, diagnostics, URLs, credential identifiers,
//! provider request IDs, artifact paths, token values or arbitrary JSON.
//! This is an in-process publication gate, not a transport or peer identity.
use super::{Dispatch, Error, GitAction, Grant, Hash, Operation, Outcome, ResultMetadata};
use ai_domain::EvidenceId;
use serde::Serialize;
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Completion {
    pub outcome: Outcome,
    /// Trusted adapter observation, not a value supplied by a worker/model.
    pub tokens: Option<u64>,
    pub zero_additional_cost: bool,
    pub effects_resolved: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum Action {
    GitClone,
    GitFetch,
    GitPullRequestRead,
    GitPush,
    NativeProvider,
    ConnectorRead,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum Status {
    Completed,
    Failed,
    Cancelled,
}

#[derive(Serialize)]
struct Wire {
    version: u8,
    action: Action,
    status: Status,
    // No externally supplied string fields. No provider text or usage count
    // is exported in this version. The host can keep usage in its own audit.
}

/// Local-only, linear handoff from durable completion to publication.
/// No Clone, Debug, Serialize or public constructors/accessors. A restart
/// cannot reconstruct it and no persisted raw payload is needed.
pub struct PendingReceipt {
    pub(super) grant: Grant,
    pub(super) deadline_ms: u64,
    pub(super) payload: Vec<u8>,
    pub(super) digest: Hash,
}

impl PendingReceipt {
    /// Match the exact expected grant before consuming the receipt on a
    /// trusted transport. No grant, nonce, payload or digest is exposed.
    pub fn matches_grant(&self, expected: &Grant) -> bool {
        &self.grant == expected
    }

    /// The transport must finish publication before this deadline, not
    /// merely before the broader grant expiry.
    pub fn publication_deadline_ms(&self) -> u64 {
        self.deadline_ms
    }

    pub(super) fn build(
        d: &Dispatch,
        evidence: EvidenceId,
        completion: Completion,
    ) -> Result<(Self, ResultMetadata), Error> {
        if !completion.effects_resolved || completion.outcome == Outcome::Ambiguous {
            return Err(Error::Evidence);
        }
        let status = match completion.outcome {
            Outcome::Completed => Status::Completed,
            Outcome::FailedClean => Status::Failed,
            Outcome::CancelledClean => Status::Cancelled,
            Outcome::Ambiguous => return Err(Error::Evidence),
        };
        let action = match &d.access().operation {
            Operation::Git(op) => {
                if completion.tokens.is_some() {
                    return Err(Error::Evidence);
                }
                match op.action {
                    GitAction::Clone => Action::GitClone,
                    GitAction::Fetch => Action::GitFetch,
                    GitAction::PullRequestRead => Action::GitPullRequestRead,
                    GitAction::Push => Action::GitPush,
                }
            }
            Operation::Connector(_) => {
                if completion.tokens.is_some() || !completion.zero_additional_cost {
                    return Err(Error::Budget);
                }
                Action::ConnectorRead
            }
            Operation::Native(op) => {
                if !completion.zero_additional_cost
                    || !completion
                        .tokens
                        .is_some_and(|tokens| tokens <= op.max_tokens)
                {
                    return Err(Error::Budget);
                }
                Action::NativeProvider
            }
        };
        let payload = serde_json::to_vec(&Wire {
            version: 1,
            action,
            status,
        })
        .map_err(|_| Error::Evidence)?;
        let bytes = u64::try_from(payload.len()).map_err(|_| Error::Limit)?;
        if bytes > d.access().limits.max_result_bytes {
            return Err(Error::Limit);
        }
        let digest: Hash = Sha256::digest(&payload).into();
        let grant = d.grant();
        let metadata = ResultMetadata {
            grant,
            outcome: completion.outcome,
            evidence,
            result_sha256: digest,
            result_bytes: bytes,
            tokens: completion.tokens,
            zero_additional_cost: completion.zero_additional_cost,
            // Only the fixed Wire projection was verified, never diagnostics
            // or arbitrary adapter output.
            redaction_verified: true,
            effects_resolved: true,
        };
        Ok((
            Self {
                grant,
                deadline_ms: d.deadline_ms(),
                payload,
                digest,
            },
            metadata,
        ))
    }
}
