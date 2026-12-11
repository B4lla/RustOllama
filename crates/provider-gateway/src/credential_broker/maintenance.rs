//! Local host maintenance projection. The daemon owns trusted clock,
//! periodic wakeups, stop execution and reconciliation. Never send this
//! structure to a worker: the stop envelopes are internal authority data.
use super::Grant;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub expired_count: usize,
    pub deferred: bool,
    pub stop_required: Vec<Grant>,
    pub next_deadline_ms: Option<u64>,
    pub available: bool,
}
