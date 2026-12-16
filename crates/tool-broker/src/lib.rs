//! F05 lab: pure authorization decisions. Not an authenticated service or OS sandbox.
pub mod connector_artifact;
#[cfg(feature = "mcp-http-lab")]
pub mod connector_http;
pub mod connector_oauth;
#[cfg(all(feature = "mcp-http-lab", feature = "oauth-loopback-lab"))]
pub mod connector_session;
pub mod connectors;
#[cfg(feature = "signed-package-lab")]
pub mod extension_isolation;
pub mod installation_journal;
pub mod marketplace_catalog;
pub mod mcp_discovery;
#[cfg(feature="mcp-authorized-http-lab")]
pub mod mcp_call;
pub mod mcp_legacy;
#[cfg(feature = "mcp-http-lab")]
pub mod mcp_sse;
pub mod oauth_discovery;
#[cfg(feature = "oauth-loopback-lab")]
pub mod oauth_loopback;
#[cfg(feature = "registry-http-lab")]
pub mod registry_http;
pub mod registry_sync;
pub mod schema;
#[cfg(feature = "signed-package-lab")]
pub mod signed_package;
pub mod toolset;
pub mod web_policy;

use ai_domain::{ConversationId, OwnerId, ProjectId, WorkspaceId};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scope {
    pub owner: OwnerId,
    pub workspace: WorkspaceId,
    pub project: Option<ProjectId>,
    pub conversation: Option<ConversationId>,
}

impl Scope {
    /// Parse exact typed scope identifiers for local operator adapters.
    /// This validates syntax only; it confers no authentication or grant.
    pub fn parse_operator_scope(
        owner: &str,
        workspace: &str,
        project: Option<&str>,
        conversation: &str,
    ) -> Result<Self, ai_domain::ContractError> {
        Ok(Self {
            owner: OwnerId::parse(owner)?,
            workspace: WorkspaceId::parse(workspace)?,
            project: project.map(ProjectId::parse).transpose()?,
            conversation: Some(ConversationId::parse(conversation)?),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Read,
    Write,
    Execute,
    Network,
    Credential,
    Delete,
    GitMutation,
    Install,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Deny,
    Ask,
    Allow,
}

/// Combine independently authoritative restrictions. Deny dominates Ask,
/// which dominates Allow. A missing grant must be represented as Deny.
pub fn restrict(left: Decision, right: Decision) -> Decision {
    match (left, right) {
        (Decision::Deny, _) | (_, Decision::Deny) => Decision::Deny,
        (Decision::Ask, _) | (_, Decision::Ask) => Decision::Ask,
        _ => Decision::Allow,
    }
}

/// The trusted tool adapter must hash canonical arguments, target, preconditions,
/// and effective limits. A model-provided hash is not an authoritative fingerprint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub scope: Scope,
    pub action: Action,
    pub fingerprint: [u8; 32],
}

#[derive(Debug, Clone)]
pub struct Rule {
    pub scope: Scope,
    pub action: Action,
    pub decision: Decision,
    /// None applies to the whole action in this exact scope.
    pub fingerprint: Option<[u8; 32]>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rejection {
    Denied,
    ApprovalRequired,
    Mismatch,
    Expired,
    InvalidLifetime,
}

/// In-memory only; intentionally neither Clone nor serializable. The trusted
/// approval handler must issue it only after an actual user confirmation.
pub struct Approval {
    request: Request,
    issued_ms: u64,
    expires_ms: u64,
}
impl Approval {
    /// Upper bound for an operation that consumes this exact review.
    pub fn expires_ms(&self) -> u64 { self.expires_ms }
}
/// A linear, request-bound authorization; not a bearer token for IPC.
pub struct Authorized {
    request: Request,
    validity: Option<(u64, u64)>,
}
impl Authorized {
    pub fn matches(self, request: &Request, now_ms: u64) -> bool {
        self.request == *request
            && self
                .validity
                .is_none_or(|(issued, expires)| now_ms >= issued && now_ms < expires)
    }
}

/// Additional restrictive settings for an authenticated exact scope.
/// Unlike a Rule, this cannot create an Ask/Allow decision when the base
/// authority denies or has no matching grant.
#[derive(Debug, Clone)]
pub struct Restriction {
    pub scope: Scope,
    pub action: Action,
    pub require_review: bool,
    pub disabled: bool,
}
#[derive(Default)]
pub struct Policy {
    rules: Vec<Rule>,
    restrictions: Vec<Restriction>,
}
impl Policy {
    pub fn new(rules: Vec<Rule>) -> Self {
        Self {
            rules,
            restrictions: Vec::new(),
        }
    }
    /// Consume the current authority projection, adding only stricter rules.
    /// No grant, credential or scope identity can originate in settings.
    /// The host must rebuild from live authoritative policy before dispatch.
    pub fn restrict(
        mut self,
        scope: &Scope,
        restrictions: Vec<Restriction>,
        host_authorized: bool,
    ) -> Result<Self, Rejection> {
        if !host_authorized
            || restrictions.len() > 8
            || self
                .restrictions
                .len()
                .checked_add(restrictions.len())
                .is_none_or(|n| n > 256)
            || restrictions
                .iter()
                .any(|r| &r.scope != scope || (!r.require_review && !r.disabled))
        {
            return Err(Rejection::Denied);
        }
        self.restrictions.extend(restrictions);
        Ok(self)
    }
    /// Exact scopes only; deny wins, then ask, then allow. No implicit inheritance.
    pub fn decide(&self, request: &Request) -> Decision {
        let mut result = None;
        for rule in &self.rules {
            if rule.scope != request.scope
                || rule.action != request.action
                || rule
                    .fingerprint
                    .is_some_and(|hash| hash != request.fingerprint)
            {
                continue;
            }
            result =
                Some(result.map_or(rule.decision, |previous| restrict(previous, rule.decision)));
        }
        let mut effective = result.unwrap_or(Decision::Deny);
        for r in &self.restrictions {
            if r.scope != request.scope || r.action != request.action {
                continue;
            }
            effective = restrict(
                effective,
                if r.disabled {
                    Decision::Deny
                } else {
                    Decision::Ask
                },
            );
        }
        effective
    }
    pub fn approve(
        &self,
        request: &Request,
        issued_ms: u64,
        expires_ms: u64,
    ) -> Result<Approval, Rejection> {
        if self.decide(request) != Decision::Ask {
            return Err(Rejection::Denied);
        }
        if expires_ms <= issued_ms {
            return Err(Rejection::InvalidLifetime);
        }
        Ok(Approval {
            request: request.clone(),
            issued_ms,
            expires_ms,
        })
    }
    /// Re-evaluate current policy. Consume any supplied approval, even on failure.
    pub fn authorize(
        &self,
        request: &Request,
        approval: Option<Approval>,
        now_ms: u64,
    ) -> Result<Authorized, Rejection> {
        let decision = self.decide(request);
        if decision == Decision::Deny {
            return Err(Rejection::Denied);
        }
        let mut validity = None;
        if let Some(grant) = approval {
            if grant.request != *request {
                return Err(Rejection::Mismatch);
            }
            if now_ms < grant.issued_ms || now_ms >= grant.expires_ms {
                return Err(Rejection::Expired);
            }
            validity = Some((grant.issued_ms, grant.expires_ms));
        } else if decision == Decision::Ask {
            return Err(Rejection::ApprovalRequired);
        }
        Ok(Authorized {
            request: request.clone(),
            validity,
        })
    }
}
