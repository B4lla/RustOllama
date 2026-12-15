//! Local read-only connector consumer. No generic HTTP, MCP tool dispatch,
//! arbitrary URL, tool name, arguments, or credential export. Actual official
//! adapters, authentication, rate/cost verification and transport belong to
//! the trusted principal host. The catalogue is intentionally small.
use super::{AccountKey, Dispatch, Hash, Operation, Outcome};
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Connector {
    Vercel,
    Neon,
    Stripe,
}
impl Connector {
    pub fn provider_id(self) -> &'static str {
        match self {
            Self::Vercel => "vercel",
            Self::Neon => "neon",
            Self::Stripe => "stripe",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadAction {
    VercelProject,
    NeonProject,
    StripeProduct,
}
impl ReadAction {
    pub fn connector(self) -> Connector {
        match self {
            Self::VercelProject => Connector::Vercel,
            Self::NeonProject => Connector::Neon,
            Self::StripeProduct => Connector::Stripe,
        }
    }
    fn tag(self) -> &'static [u8] {
        match self {
            Self::VercelProject => b"vercel_project",
            Self::NeonProject => b"neon_project",
            Self::StripeProduct => b"stripe_product",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Scope,
    Unsupported,
    UntrustedHost,
}

/// The resource and tenant are opaque registry references, NOT credential
/// locators, raw API identifiers or connection strings. The trusted adapter
/// resolves them within the exact account/tenant, never from worker text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    action: ReadAction,
    tenant: Hash,
    resource: Hash,
}
impl Request {
    pub fn new(action: ReadAction, tenant: Hash, resource: Hash) -> Result<Self, Error> {
        if tenant == [0; 32] || resource == [0; 32] {
            return Err(Error::Invalid);
        }
        Ok(Self {
            action,
            tenant,
            resource,
        })
    }
    pub fn action(&self) -> ReadAction {
        self.action
    }
    pub fn tenant(&self) -> Hash {
        self.tenant
    }
    pub fn resource(&self) -> Hash {
        self.resource
    }
    pub fn operation(&self) -> ConnectorOperation {
        let mut h = Sha256::new();
        h.update(b"rustollama.connector.read.v1");
        h.update(self.action.tag());
        h.update(self.tenant);
        h.update(self.resource);
        ConnectorOperation(Kind::Fixed {
            action: self.action,
            tenant: self.tenant,
            resource: self.resource,
            digest: h.finalize().into(),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Kind {
    Fixed { action: ReadAction, tenant: Hash, resource: Hash, digest: Hash },
    #[cfg(feature = "connector-mcp")]
    Mcp(Box<super::mcp_adapter::McpOperation>),
    #[cfg(feature="connector-mcp-oauth")]
    Discovery(Box<super::mcp_adapter::discovery::Operation>),
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectorOperation(Kind);
impl ConnectorOperation {
    pub fn digest(&self) -> Hash {
        match &self.0 {
            Kind::Fixed { digest, .. } => *digest,
            #[cfg(feature = "connector-mcp")]
            Kind::Mcp(op) => op.digest(),
            #[cfg(feature="connector-mcp-oauth")]
            Kind::Discovery(op)=>op.digest(),
        }
    }
    #[cfg(feature = "connector-mcp")]
    pub(super) fn from_mcp(op: super::mcp_adapter::McpOperation) -> Self {
        Self(Kind::Mcp(Box::new(op)))
    }
    #[cfg(feature = "connector-mcp")]
    pub fn mcp(&self) -> Option<&super::mcp_adapter::McpOperation> {
        match &self.0 { Kind::Mcp(op) => Some(op), _=>None }
    }
    #[cfg(feature="connector-mcp-oauth")]
    pub(super) fn from_discovery(op:super::mcp_adapter::discovery::Operation)->Self{
        Self(Kind::Discovery(Box::new(op)))
    }
    #[cfg(feature="connector-mcp-oauth")]
    pub fn discovery(&self)->Option<&super::mcp_adapter::discovery::Operation>{
        match &self.0{Kind::Discovery(op)=>Some(op),_=>None}
    }
    #[cfg(feature="connector-mcp")]
    pub(super) fn requires_typed_completion(&self)->bool{!matches!(&self.0,Kind::Fixed{..})}
    pub(super) fn valid_for(&self, account: &AccountKey) -> bool {
        match &self.0 {
            Kind::Fixed { action, tenant, resource, .. } =>
                account.provider.as_str() == action.connector().provider_id()
                    && Request::new(*action, *tenant, *resource).is_ok_and(|r| r.operation() == *self),
            #[cfg(feature = "connector-mcp")]
            Kind::Mcp(op) => op.account() == account,
            #[cfg(feature="connector-mcp-oauth")]
            Kind::Discovery(op)=>op.account()==account,
        }
    }
    pub(super) fn valid_access(&self, _access: &super::Access, _now: u64) -> bool {
        match &self.0 {
            Kind::Fixed { .. } => true,
            #[cfg(feature = "connector-mcp")]
            Kind::Mcp(op) => op.valid_access(_access, _now),
            #[cfg(feature="connector-mcp-oauth")]
            Kind::Discovery(op)=>op.valid_access(_access,_now),
        }
    }
    #[cfg(feature="connector-mcp")]
    pub(super) fn matches_typed_dispatch(&self,d:&Dispatch,now:u64)->bool{
        self.requires_typed_completion()&&matches!(&d.access().operation,Operation::Connector(c) if c==self)
            &&self.valid_access(d.access(),now)&&d.grant().audience==d.access().node
            &&now<d.deadline_ms()&&self.deadline_ms().is_some_and(|end|d.deadline_ms()<=end)
            &&d.deadline_ms()<=d.grant().expires_ms
    }
    pub(super) fn deadline_ms(&self) -> Option<u64> {
        match &self.0 {
            Kind::Fixed { .. } => None,
            #[cfg(feature = "connector-mcp")]
            Kind::Mcp(op) => Some(op.deadline_ms()),
            #[cfg(feature="connector-mcp-oauth")]
            Kind::Discovery(op)=>Some(op.deadline_ms()),
        }
    }
}

/// Trusted adapter preflight. These are host observations, not proof by
/// themselves and never accepted directly from an incoming tool request.
#[derive(Debug, Clone)]
pub struct HostObservation {
    pub account: AccountKey,
    pub operation: ConnectorOperation,
    pub policy_revision: Hash,
    pub observed_ms: u64,
    pub valid_until_ms: u64,
    pub official_adapter_verified: bool,
    pub account_and_tenant_verified: bool,
    pub resource_verified: bool,
    pub read_scope_verified: bool,
    pub exact_egress_verified: bool,
    pub redirects_disabled: bool,
    pub zero_additional_cost_verified: bool,
    pub no_raw_output_verified: bool,
}

pub struct Prepared {
    request: Request,
    account: AccountKey,
    deadline_ms: u64,
    max_result_bytes: u64,
}
impl Prepared {
    pub fn request(&self) -> &Request {
        &self.request
    }
    pub fn account(&self) -> &AccountKey {
        &self.account
    }
    pub fn deadline_ms(&self) -> u64 {
        self.deadline_ms
    }
    pub fn max_result_bytes(&self) -> u64 {
        self.max_result_bytes
    }
}

/// Trusted in-process consumer. Receives borrowed credential bytes only
/// after the two durable intents. No secret getter or generic proxy.
/// No default adapter: never pretend a network effect succeeded.
pub trait LocalConnectorAdapter {
    fn execute(&mut self, prepared: &Prepared, secret: &[u8]) -> Outcome;
}

pub(super) fn prepare(
    now: u64,
    d: &Dispatch,
    request: &Request,
    host: &HostObservation,
) -> Result<Prepared, Error> {
    let Operation::Connector(op) = &d.access().operation else {
        return Err(Error::Unsupported);
    };
    if *op != request.operation()
        || *op != host.operation
        || !op.valid_for(&host.account)
        || host.account != d.access().credential.account
        || host.policy_revision != d.access().policy_revision
    {
        return Err(Error::Scope);
    }
    if now < host.observed_ms
        || now >= host.valid_until_ms
        || now >= d.deadline_ms()
        || host.valid_until_ms.saturating_sub(host.observed_ms) > super::MAX_TTL
        || !host.official_adapter_verified
        || !host.account_and_tenant_verified
        || !host.resource_verified
        || !host.read_scope_verified
        || !host.exact_egress_verified
        || !host.redirects_disabled
        || !host.zero_additional_cost_verified
        || !host.no_raw_output_verified
    {
        return Err(Error::UntrustedHost);
    }
    Ok(Prepared {
        request: request.clone(),
        account: host.account.clone(),
        deadline_ms: d.deadline_ms(),
        max_result_bytes: d.access().limits.max_result_bytes,
    })
}
