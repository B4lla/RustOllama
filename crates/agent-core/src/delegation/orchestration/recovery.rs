//! Observational record of an admitted dispatch *before* a physical worker
//! is launched. The record never conveys authority to reuse the dispatch.
use super::{
    Coordinator, Digest, Dispatch, Error,
    catalog::scope_digest,
    history::{RunHistory, run_key},
};
use crate::delegation::{State, id_ok};
use ai_domain::RunId;
use ai_tool_broker::Scope;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

const VERSION: u16 = 1;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DispatchIntent {
    version: u16,
    scope: Digest,
    run_key: Digest,
    run: String,
    task: String,
    agent: String,
    node: u64,
    token_budget: u64,
    fingerprint: Digest,
}

impl DispatchIntent {
    pub fn run_key(&self) -> Digest {
        self.run_key
    }

    pub fn run(&self) -> &str {
        &self.run
    }

    pub fn agent(&self) -> &str {
        &self.agent
    }

    pub fn task(&self) -> &str {
        &self.task
    }

    pub fn token_budget(&self) -> u64 {
        self.token_budget
    }

    pub fn node(&self) -> u64 {
        self.node
    }

    pub fn validate_for(&self, scope: &Scope) -> Result<(), Error> {
        if self.scope != scope_digest(scope)? {
            return Err(crate::delegation::Error::Scope.into());
        }
        if self.version != VERSION
            || self.run_key == [0; 32]
            || self.fingerprint == [0; 32]
            || !id_ok(&self.run)
            || !id_ok(&self.task)
            || !id_ok(&self.agent)
            || self.node == 0
            || self.token_budget == 0
        {
            return Err(Error::Invalid);
        }
        Ok(())
    }

    /// Check that the closed host record accounts for this exact run and
    /// task. This is a history join, not physical release authorization.
    pub fn covered_by(&self, end: &RunHistory) -> bool {
        self.run_key == end.key()
            && self.run == end.run()
            && end.tasks().iter().any(|t| {
                t.task == self.task
                    && t.agent == self.agent
                    && t.node == Some(self.node)
                    && t.token_budget == self.token_budget
                    && t.intent_fingerprint == Some(self.fingerprint)
            })
    }
}

/// Can't be constructed from JSON, a recovered record, or a proposed task.
pub struct CapturedIntent(DispatchIntent);

impl CapturedIntent {
    pub fn intent(&self) -> &DispatchIntent {
        &self.0
    }
}

impl Coordinator {
    /// Capture the exact current reservation. The host must persist it before
    /// issuing the external launch. A capture does not itself call a runner.
    pub fn checkpoint_dispatch(
        &self,
        scope: &Scope,
        parent: &RunId,
        dispatch: &Dispatch,
    ) -> Result<CapturedIntent, Error> {
        self.dag.check(scope, parent)?;
        let id = &dispatch.reservation.task;
        if self.dispatches.get(id) != Some(dispatch)
            || self.dag.state(scope, parent, id)? != State::Running
            || self.dag.now >= dispatch.reservation.deadline_ms
        {
            return Err(Error::Stale);
        }
        let task = self.dag.admitted_task(scope, parent, id)?;
        let scope_hash = scope_digest(scope)?;
        let intent = DispatchIntent {
            version: VERSION,
            scope: scope_hash,
            run_key: run_key(scope_hash, self.epoch, parent),
            run: parent.as_str().into(),
            task: id.clone(),
            agent: task.agent.clone(),
            node: dispatch.candidate.node,
            token_budget: task.tokens,
            fingerprint: fingerprint(dispatch),
        };
        intent.validate_for(scope)?;
        Ok(CapturedIntent(intent))
    }
}

pub(super) fn fingerprint(dispatch: &Dispatch) -> Digest {
    let mut sha = Sha256::new();
    sha.update(b"rustollama/f15/dispatch-intent/v1");
    sha.update(dispatch.reservation.fence);
    sha.update(dispatch.reservation.node_epoch);
    sha.update(dispatch.reservation.configuration);
    sha.update(dispatch.reservation.snapshot);
    if let Some(host) = dispatch.candidate.local_host {
        // Keep old dispositions byte-identical when no host pin was used.
        sha.update(b"\0f15-local-host-v1\0");
        sha.update(host);
    }
    sha.finalize().into()
}
