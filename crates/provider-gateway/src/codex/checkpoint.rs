//! Durable checkpoint metadata for the existing Codex profile journal.
//! No raw native IDs, paths, prompt, credential, lease or permission is
//! restored. The principal must resolve references and verify the live
//! registry, authoritative history, process exit and storage anchor.
use crate::{
    Billing, Mode, ThreadId, ThreadOrigin,
    lifecycle::{
        Digest,
        sessions::{NativeRef, Segment},
    },
};
use ai_domain::{EvidenceId, RunId};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Anchor {
    pub sequence: u64,
    pub tail: Digest,
}

fn field(h: &mut Sha256, b: &[u8]) {
    h.update((b.len() as u64).to_le_bytes());
    h.update(b);
}
fn nonzero(d: Digest) -> bool {
    d != [0; 32]
}
fn valid_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Stable selection identity across a new negotiation and process epoch.
/// Excludes time-limited authorization and negotiated capabilities.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Stamp {
    pub thread: String,
    pub selection: Digest,
    pub generation: u64,
    pub workspace: Digest,
    pub policy: Digest,
    pub history: Digest,
}
impl Stamp {
    pub(crate) fn from_segment(s: &Segment) -> Option<Self> {
        let b = s.thread.binding();
        let v = b.selection();
        if b.billing() != Billing::Subscription
            || v.mode != Mode::NativeAgent
            || v.account.provider.as_str() != "codex"
            || v.account.owner != v.scope.owner
        {
            return None;
        }
        let mut h = Sha256::new();
        for bytes in [
            b"rust-ai/codex-checkpoint-selection/v1".as_slice(),
            v.scope.owner.as_str().as_bytes(),
            v.scope.workspace.as_str().as_bytes(),
            v.scope
                .project
                .as_ref()
                .map_or("", |x| x.as_str())
                .as_bytes(),
            v.scope.conversation.as_str().as_bytes(),
            v.account.provider.as_str().as_bytes(),
            v.account.account.as_str().as_bytes(),
            v.model.as_str().as_bytes(),
            v.effort.as_ref().map_or("", |x| x.as_str()).as_bytes(),
            s.thread.id().as_str().as_bytes(),
        ] {
            field(&mut h, bytes);
        }
        match s.thread.origin() {
            ThreadOrigin::New => field(&mut h, b"new"),
            ThreadOrigin::Handoff { previous, review } => {
                field(&mut h, b"handoff");
                field(&mut h, previous.as_str().as_bytes());
                field(&mut h, review.as_str().as_bytes());
            }
        }
        let stamp = Self {
            thread: s.thread.id().as_str().into(),
            selection: h.finalize().into(),
            generation: s.generation,
            workspace: s.workspace_revision,
            policy: s.policy_revision,
            history: s.history,
        };
        stamp.valid().then_some(stamp)
    }
    pub(crate) fn valid(&self) -> bool {
        valid_id(&self.thread)
            && self.generation > 0
            && [self.selection, self.workspace, self.policy, self.history]
                .into_iter()
                .all(nonzero)
    }
    pub(crate) fn same_segment(&self, next: &Self) -> bool {
        self.thread == next.thread
            && self.selection == next.selection
            && self.generation == next.generation
            && self.policy == next.policy
    }
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Claim {
    pub stamp: Stamp,
    pub previous: Option<Digest>,
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Saved {
    pub stamp: Stamp,
    pub profile_generation: u64,
    pub profile: Digest,
    pub identity: Digest,
    pub release: Digest,
    pub native: Digest,
    pub checkpoint: Digest,
    pub run: String,
    pub mapping_evidence: String,
    pub terminal_evidence: String,
    pub checkpoint_evidence: String,
}
impl Saved {
    pub(crate) fn valid(&self) -> bool {
        self.stamp.valid()
            && self.profile_generation > 0
            && [
                self.profile,
                self.identity,
                self.release,
                self.native,
                self.checkpoint,
            ]
            .into_iter()
            .all(nonzero)
            && valid_id(&self.run)
            && [
                &self.mapping_evidence,
                &self.terminal_evidence,
                &self.checkpoint_evidence,
            ]
            .into_iter()
            .all(|s| valid_id(s))
            && self.mapping_evidence != self.terminal_evidence
            && self.mapping_evidence != self.checkpoint_evidence
            && self.terminal_evidence != self.checkpoint_evidence
    }
    pub(crate) fn mapping(&self) -> Option<NativeRef> {
        Some(NativeRef {
            thread: ThreadId::parse(&self.stamp.thread).ok()?,
            native: self.native,
            profile: self.profile,
            identity: self.identity,
            checkpoint: self.checkpoint,
            history: self.stamp.history,
            evidence: EvidenceId::parse(&self.mapping_evidence).ok()?,
        })
    }
}
/// Read-only metadata; never a grant or raw provider identifier.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckpointView {
    pub thread: ThreadId,
    pub segment_generation: u64,
    pub profile_generation: u64,
    pub workspace_revision: Digest,
    pub policy_revision: Digest,
    pub history: Digest,
    pub profile: Digest,
    pub identity: Digest,
    pub release: Digest,
    pub native: Digest,
    pub checkpoint: Digest,
    pub last_run: RunId,
}
impl Saved {
    pub(crate) fn view(&self) -> Option<CheckpointView> {
        Some(CheckpointView {
            thread: ThreadId::parse(&self.stamp.thread).ok()?,
            segment_generation: self.stamp.generation,
            profile_generation: self.profile_generation,
            workspace_revision: self.stamp.workspace,
            policy_revision: self.stamp.policy,
            history: self.stamp.history,
            profile: self.profile,
            identity: self.identity,
            release: self.release,
            native: self.native,
            checkpoint: self.checkpoint,
            last_run: RunId::parse(&self.run).ok()?,
        })
    }
}
/// Fresh principal observation, not an incoming provider/IPC assertion.
/// The anchor must come from an independent monotonic authority, not the
/// same file being reopened. A mismatch blocks recovery, not rollback.
pub struct RestoreReview {
    pub anchor: Anchor,
    pub generation: u64,
    pub profile: Digest,
    pub identity: Digest,
    pub release: Digest,
    pub last_run: RunId,
    pub checkpoint: Digest,
    pub evidence: EvidenceId,
    pub observed_ms: u64,
    pub expires_ms: u64,
    pub confirmed: bool,
    pub ownership_verified: bool,
    pub history_verified: bool,
    pub no_unresolved_effects: bool,
    pub no_live_workers: bool,
    pub registry_verified: bool,
    pub current_segment_verified: bool,
    pub local_session_live: bool,
    pub read_only_profile_verified: bool,
}
