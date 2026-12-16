//! Human-only terminal control plane. No terminal bytes, replay buffer,
//! clipboard, prompt injection, shell, credential or model-facing interface.
//! This is an attestation boundary, NOT an implemented renderer/PTY or
//! authentication mechanism. A trusted native host must enforce the policy.
use super::{ProcessRef, Review};
use ai_domain::EvidenceId;

/// No retained transcript means no raw output history, disk or model export
/// by RustOllama. Provider/OS history and live renderer memory require separate
/// review; this contract does not erase them or prove their absence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Privacy {
    pub human_surface_only: bool,
    pub no_raw_replay: bool,
    pub no_capture_or_export: bool,
    pub no_model_input_or_output: bool,
    pub no_clipboard_bridge: bool,
    pub no_automatic_input: bool,
}
impl Privacy {
    pub fn valid(&self) -> bool {
        self.human_surface_only
            && self.no_raw_replay
            && self.no_capture_or_export
            && self.no_model_input_or_output
            && self.no_clipboard_bridge
            && self.no_automatic_input
    }
}
/// Opaque surface ID is scoped to an exact native process and review. It is
/// not an OS handle, login token or a user authorization in its own right.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Binding {
    pub review: Review,
    pub process: ProcessRef,
    pub surface: EvidenceId,
    pub privacy: Privacy,
}
impl Binding {
    pub(super) fn valid(&self, review: &Review, process: &ProcessRef) -> bool {
        &self.review == review
            && &self.process == process
            && process.pid != 0
            && process.start_identity != 0
            && self.privacy.valid()
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    Sealed,
    HumanOnly { until_ms: u64 },
    Closed,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Observation {
    Bound {
        binding: Binding,
        access: Access,
    },
    /// Native host independently verifies absence of surface, input routes
    /// and handles. Required on restart; not inferred from missing PID.
    Absent {
        review: Review,
        evidence: EvidenceId,
    },
    Unknown,
}
impl Observation {
    pub(super) fn sealed(&self, expected: &Binding) -> bool {
        matches!(self, Self::Bound { binding, access: Access::Sealed } if binding == expected)
    }
    pub(super) fn granted(&self, expected: &Binding, until_ms: u64) -> bool {
        matches!(self, Self::Bound { binding, access: Access::HumanOnly { until_ms: observed } }
            if binding == expected && *observed == until_ms)
    }
    pub(super) fn absent(
        &self,
        review: &Review,
        release: &EvidenceId,
        reconciliation: Option<&EvidenceId>,
    ) -> bool {
        matches!(self, Self::Absent { review: r, evidence } if r == review &&
            evidence != release && Some(evidence) != reconciliation &&
            ![&review.verified.official_binary, &review.verified.permitted_interactive_use,
                &review.verified.subscription_no_extra_charge, &review.verified.effective_config_review,
                &review.verified.workspace_review].contains(&evidence))
    }
}
