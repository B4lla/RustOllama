//! One-shot termination of an observed stateful 2025 MCP session.
//! No session header in logs, cache, model context or review metadata.
use super::{Error, Hash, Target, Version, field, hash, valid_session};
use crate::{Action, Approval, Decision, Policy, Request, connector_oauth::Binding};
use sha2::{Digest, Sha256};

const WINDOW: u64 = 60_000;
pub struct Plan {
    target: Target,
    version: Version,
    #[cfg_attr(not(feature = "mcp-http-lab"), allow(dead_code))]
    session: String,
    issued: u64,
    expires: u64,
    request: Request,
}
pub struct Attempt {
    plan: Plan,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Acknowledged,
    NotFound,
    Unsupported,
    NotSent,
    Unknown,
}
pub struct Receipt {
    id: Hash,
    outcome: Outcome,
}

fn binding(t: &Target) -> Binding {
    Binding {
        scope: t.scope.clone(),
        connector: t.binding.key.connector.clone(),
        account: t.binding.key.account.clone(),
        manifest: t.binding.manifest_sha256,
        account_epoch: t.account_epoch,
        policy_revision: t.binding.policy_revision,
    }
}
impl Plan {
    pub(super) fn new(
        target: Target,
        version: Version,
        session: String,
        now: u64,
    ) -> Result<Self, Error> {
        if !target.valid() || !valid_session(&session) {
            return Err(Error::Invalid);
        }
        let expires = now.checked_add(WINDOW).ok_or(Error::Capacity)?;
        let mut nonce = [0u8; 32];
        getrandom::fill(&mut nonce).map_err(|_| Error::Invalid)?;
        if nonce == [0; 32] {
            return Err(Error::Invalid);
        }
        let mut h = Sha256::new();
        h.update(b"f17-mcp-close-v1");
        target.feed(&mut h);
        field(&mut h, version.as_str().as_bytes());
        h.update(hash(session.as_bytes()));
        h.update(nonce);
        h.update(now.to_le_bytes());
        h.update(expires.to_le_bytes());
        let request = Request {
            scope: target.scope.clone(),
            action: Action::Network,
            fingerprint: h.finalize().into(),
        };
        Ok(Self {
            target,
            version,
            session,
            issued: now,
            expires,
            request,
        })
    }
    pub fn request(&self) -> &Request {
        &self.request
    }
    pub fn target(&self) -> &Target {
        &self.target
    }
    pub fn authorize(
        self,
        live: &Target,
        policy: &Policy,
        approval: Approval,
        now: u64,
    ) -> Result<Attempt, Error> {
        if live != &self.target {
            return Err(Error::Stale);
        }
        if now < self.issued || now >= self.expires {
            return Err(Error::Expired);
        }
        if policy.decide(&self.request) != Decision::Ask {
            return Err(Error::Denied);
        }
        if !policy
            .authorize(&self.request, Some(approval), now)
            .map_err(|_| Error::Denied)?
            .matches(&self.request, now)
        {
            return Err(Error::Denied);
        }
        Ok(Attempt { plan: self })
    }
}
impl Attempt {
    pub fn id(&self) -> Hash {
        self.plan.request.fingerprint
    }
    pub fn target(&self) -> &Target {
        &self.plan.target
    }
    pub fn binding(&self) -> Binding {
        binding(self.target())
    }
    pub fn endpoint(&self) -> &str {
        &self.plan.target.endpoint
    }
    pub fn version(&self) -> Version {
        self.plan.version
    }
    pub fn check(&self, live: &Binding, now: u64) -> Result<(), Error> {
        if &self.binding() != live {
            return Err(Error::Stale);
        }
        if now < self.plan.issued || now >= self.plan.expires {
            return Err(Error::Expired);
        }
        Ok(())
    }
    #[cfg(feature = "mcp-http-lab")]
    pub(crate) fn session(&self) -> &str {
        &self.plan.session
    }
    #[cfg(any(test, feature = "mcp-http-lab"))]
    pub(crate) fn receipt(self, outcome: Outcome) -> Receipt {
        Receipt {
            id: self.id(),
            outcome,
        }
    }
}
impl Receipt {
    pub fn id(&self) -> Hash {
        self.id
    }
    pub fn outcome(&self) -> Outcome {
        self.outcome
    }
}
/// 404 and 405 remain distinct from positive acknowledgement. No retry.
#[cfg(any(test, feature = "mcp-http-lab"))]
pub(crate) fn classify(status: u16) -> Outcome {
    match status {
        200 | 204 => Outcome::Acknowledged,
        404 => Outcome::NotFound,
        405 => Outcome::Unsupported,
        _ => Outcome::Unknown,
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn response_statuses_are_not_collapsed() {
        assert_eq!(classify(200), Outcome::Acknowledged);
        assert_eq!(classify(204), Outcome::Acknowledged);
        assert_eq!(classify(404), Outcome::NotFound);
        assert_eq!(classify(405), Outcome::Unsupported);
        for n in [202, 301, 401, 403, 429, 500] {
            assert_eq!(classify(n), Outcome::Unknown);
        }
    }
}
