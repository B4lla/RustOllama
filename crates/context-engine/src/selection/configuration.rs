//! Versioned D57 policy resolution. The host authenticates the workspace,
//! account/model identity and provider capabilities; policy is not a grant.
use super::{
    Session,
    compaction::{Plan, Settings, Threshold, Trigger},
};
use crate::{Activity, Budget, Error, Hash, Scope};
use ai_domain::Support;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const MAX_POLICY_BYTES: usize = 256 * 1024;
const MAX_RULES: usize = 512;
pub const LOCAL_PROVIDER: &str = "local";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Mode {
    Disabled,
    Native,
    Manual,
    Absolute(u64),
    Percent(u8),
}

/// Optional selectors combine with AND. Conversation > project > account
/// > model > provider; ambiguity at the same tier fails closed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    pub provider: String,
    pub model: Option<Hash>,
    pub account: Option<String>,
    pub project: Option<String>,
    pub conversation: Option<String>,
    pub mode: Option<Mode>,
    pub cooldown_turns: Option<u64>,
    pub minimum_reduction_percent: Option<u8>,
}
impl Rule {
    fn tier(&self) -> usize {
        if self.conversation.is_some() {
            4
        } else if self.project.is_some() {
            3
        } else if self.account.is_some() {
            2
        } else if self.model.is_some() {
            1
        } else {
            0
        }
    }
    fn validate(&self) -> Result<(), Error> {
        if !crate::valid_id(&self.provider)
            || self.model == Some([0; 32])
            || [&self.account, &self.project, &self.conversation]
                .into_iter()
                .flatten()
                .any(|id| !crate::valid_id(id))
            || (self.provider == LOCAL_PROVIDER && self.account.is_some())
            || (self.provider == LOCAL_PROVIDER && self.mode == Some(Mode::Native))
            || matches!(
                self.mode,
                Some(Mode::Absolute(0) | Mode::Percent(0 | 101..=255))
            )
            || self.cooldown_turns == Some(0)
            || self
                .minimum_reduction_percent
                .is_some_and(|p| !(1..=100).contains(&p))
            || (self.mode.is_none()
                && self.cooldown_turns.is_none()
                && self.minimum_reduction_percent.is_none())
        {
            return Err(Error::Invalid);
        }
        Ok(())
    }
    fn matches(&self, r: &Request<'_>) -> bool {
        self.provider == r.provider
            && self.model.is_none_or(|m| m == r.model)
            && self.account.as_deref().is_none_or(|a| Some(a) == r.account)
            && self
                .project
                .as_deref()
                .is_none_or(|p| r.scope.project.as_ref().is_some_and(|id| id.as_str() == p))
            && self
                .conversation
                .as_deref()
                .is_none_or(|c| c == r.scope.conversation.as_str())
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Head {
    pub generation: u64,
    pub digest: Hash,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    version: u32,
    owner: String,
    workspace: String,
    generation: u64,
    rules: Vec<Rule>,
}
pub struct Book {
    doc: Document,
    bytes: Vec<u8>,
    head: Head,
}
impl Book {
    pub fn new(scope: &Scope, generation: u64, rules: Vec<Rule>) -> Result<Self, Error> {
        Self::from_document(Document {
            version: 1,
            owner: scope.owner.as_str().into(),
            workspace: scope.workspace.as_str().into(),
            generation,
            rules,
        })
    }
    fn from_document(doc: Document) -> Result<Self, Error> {
        if doc.version != 1
            || doc.generation == 0
            || !crate::valid_id(&doc.owner)
            || !crate::valid_id(&doc.workspace)
        {
            return Err(Error::Invalid);
        }
        if doc.rules.len() > MAX_RULES {
            return Err(Error::Capacity);
        }
        for (i, rule) in doc.rules.iter().enumerate() {
            rule.validate()?;
            if doc.rules[..i].iter().any(|r| {
                r.provider == rule.provider
                    && r.model == rule.model
                    && r.account == rule.account
                    && r.project == rule.project
                    && r.conversation == rule.conversation
            }) {
                return Err(Error::Duplicate);
            }
        }
        let bytes = serde_json::to_vec(&doc).map_err(|_| Error::Invalid)?;
        if bytes.len() > MAX_POLICY_BYTES {
            return Err(Error::Capacity);
        }
        let head = Head {
            generation: doc.generation,
            digest: Sha256::digest(&bytes).into(),
        };
        Ok(Self { doc, bytes, head })
    }
    pub fn decode(scope: &Scope, head: Head, bytes: &[u8]) -> Result<Self, Error> {
        if bytes.len() > MAX_POLICY_BYTES {
            return Err(Error::Capacity);
        }
        let doc = serde_json::from_slice(bytes).map_err(|_| Error::Invalid)?;
        let book = Self::from_document(doc)?;
        book.check_scope(scope)?;
        if book.head != head || book.bytes != bytes {
            return Err(Error::Stale);
        }
        Ok(book)
    }
    pub fn head(&self) -> Head {
        self.head
    }
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }
    pub fn check_scope(&self, scope: &Scope) -> Result<(), Error> {
        if self.doc.owner != scope.owner.as_str() || self.doc.workspace != scope.workspace.as_str()
        {
            return Err(Error::Protected);
        }
        Ok(())
    }
    /// The caller provides conservative resource limits. Only policy fields
    /// override those defaults, never the resource ceilings.
    pub fn resolve(
        &self,
        request: Request<'_>,
        budget: Budget,
        limits: Settings,
    ) -> Result<Resolved, Error> {
        self.check_scope(request.scope)?;
        if !crate::valid_id(request.provider)
            || request.model == [0; 32]
            || request.account.is_some_and(|a| !crate::valid_id(a))
            || (request.provider == LOCAL_PROVIDER && request.account.is_some())
        {
            return Err(Error::Invalid);
        }
        let mut selected: [Option<&Rule>; 5] = [None; 5];
        for rule in self.doc.rules.iter().filter(|r| r.matches(&request)) {
            let slot = &mut selected[rule.tier()];
            if slot.is_some() {
                return Err(Error::Duplicate);
            }
            *slot = Some(rule);
        }
        let local = request.provider == LOCAL_PROVIDER;
        let mut mode = if local {
            Mode::Percent(75)
        } else {
            Mode::Native
        };
        let mut settings = Settings::local_candidate(
            limits.keep_recent_history,
            limits.max_sources,
            limits.max_source_bytes,
            limits.max_summary_bytes,
        );
        for rule in selected.into_iter().flatten() {
            if let Some(value) = rule.mode {
                mode = value;
            }
            if let Some(value) = rule.cooldown_turns {
                settings.cooldown_turns = value;
            }
            if let Some(value) = rule.minimum_reduction_percent {
                settings.minimum_reduction_percent = value;
            }
        }
        let effective = budget.input_limit()?;
        let threshold = match mode {
            Mode::Disabled | Mode::Native | Mode::Manual => None,
            Mode::Absolute(n) => Some(n),
            Mode::Percent(p) => Some((u128::from(effective) * u128::from(p) / 100) as u64),
        };
        if threshold.is_some_and(|n| n == 0 || n > effective) {
            return Err(Error::Invalid);
        }
        let route = if mode == Mode::Disabled {
            Route::Disabled
        } else if local {
            settings.threshold = match mode {
                Mode::Manual => Threshold::Manual,
                Mode::Absolute(n) => Threshold::Absolute(n),
                Mode::Percent(p) => Threshold::Percent(p),
                _ => return Err(Error::Invalid),
            };
            settings.validate(effective)?;
            Route::Local(settings)
        } else if request.native_support == Support::Supported {
            // Metadata only; a provider adapter must confirm native support,
            // usage/threshold semantics and its own authorization at dispatch.
            Route::ProviderNative {
                mode,
                threshold,
                cooldown_turns: settings.cooldown_turns,
            }
        } else {
            Route::Unavailable(request.native_support)
        };
        Ok(Resolved {
            scope: request.scope.clone(),
            model: request.model,
            budget,
            revision: self.head.digest,
            route,
        })
    }
}
pub struct Request<'a> {
    pub scope: &'a Scope,
    pub provider: &'a str,
    pub model: Hash,
    pub account: Option<&'a str>,
    pub native_support: Support,
}
#[derive(Debug, Clone, Copy)]
pub enum Route {
    Disabled,
    Local(Settings),
    ProviderNative {
        mode: Mode,
        threshold: Option<u64>,
        cooldown_turns: u64,
    },
    Unavailable(Support),
}
pub struct Resolved {
    scope: Scope,
    model: Hash,
    budget: Budget,
    revision: Hash,
    route: Route,
}
impl Resolved {
    pub fn revision(&self) -> Hash {
        self.revision
    }
    pub fn route(&self) -> Route {
        self.route
    }
}
impl Session {
    /// Uses only the policy revision already bound to this session.
    /// The host applies policy changes by updating that revision under its lease.
    pub fn plan_configured_compaction(
        &self,
        resolved: &Resolved,
        trigger: Trigger,
        activity: Activity,
    ) -> Result<Option<Plan>, Error> {
        if self.ledger.scope != resolved.scope {
            return Err(Error::Protected);
        }
        if self.ledger.binding.model != resolved.model
            || self.ledger.budget != resolved.budget
            || self.policy_revision != resolved.revision
        {
            return Err(Error::Stale);
        }
        match resolved.route {
            Route::Local(settings) => {
                self.plan_compaction(settings, trigger, crate::policy::Authority::Local, activity)
            }
            Route::Disabled => Ok(None),
            Route::ProviderNative { .. } | Route::Unavailable(_) => Err(Error::Protected),
        }
    }
}
