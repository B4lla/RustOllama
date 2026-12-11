//! Redacted read-only projection of actual Harness transitions.
//! Running means authorized by the laboratory protocol, not OS execution.
use crate::{Failure, Harness, Revision, tools::ToolKind};
use ai_domain::{EvidenceId, RunState};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolStatus {
    Requested,
    AwaitingApproval,
    AuthorizedRunning,
    ObservedSuccess,
    Failed,
    Cancelled,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolView {
    pub call_id: u32,
    pub turn: u32,
    pub kind: ToolKind,
    pub status: ToolStatus,
    pub requested_ms: u64,
    pub updated_ms: u64,
    pub started_ms: Option<u64>,
    pub request_revision: Revision,
    pub result_revision: Option<Revision>,
    pub evidence: Option<EvidenceId>,
    pub failure: Option<Failure>,
    pub reconciliation_required: bool,
}
impl Harness {
    pub(crate) fn project_tool_transition(&mut self, state: RunState) {
        let Some(p) = self.pending.as_ref() else {
            return;
        };
        match state {
            RunState::ToolRequest => {
                self.tool_lifecycle.push(ToolView {
                    call_id: p.id,
                    turn: self.steps,
                    kind: p.call.kind(),
                    status: ToolStatus::Requested,
                    requested_ms: self.elapsed,
                    updated_ms: self.elapsed,
                    started_ms: None,
                    request_revision: self.revision,
                    result_revision: None,
                    evidence: None,
                    failure: None,
                    reconciliation_required: false,
                });
            }
            RunState::Approval | RunState::RunningTool => {
                if let Some(view) = self.tool_lifecycle.last_mut().filter(|v| v.call_id == p.id) {
                    view.status = if state == RunState::Approval {
                        ToolStatus::AwaitingApproval
                    } else {
                        view.started_ms = Some(self.elapsed);
                        ToolStatus::AuthorizedRunning
                    };
                    view.updated_ms = self.elapsed;
                }
            }
            _ => {}
        }
    }
    pub(crate) fn finish_tool(
        &mut self,
        status: ToolStatus,
        failure: Option<Failure>,
        evidence: Option<EvidenceId>,
    ) {
        let Some(p) = self.pending.as_ref() else {
            return;
        };
        if let Some(view) = self.tool_lifecycle.last_mut().filter(|v| v.call_id == p.id) {
            view.status = status;
            view.updated_ms = self.elapsed;
            view.failure = failure;
            view.result_revision = evidence.as_ref().map(|_| self.revision);
            view.evidence = evidence;
            view.reconciliation_required = self.reconcile;
        }
    }
}
