//! Opt-in OS credential custody transfer for connector OAuth. Trusted
//! principal writer only; not a provider credential broker or IPC grant.
//! No filesystem fallback, background refresh or automatic login.
use super::{Binding, Hash, Metadata, Refresh, Rotation, Token, bearer_valid, field, text, words};
use crate::{Action, Approval, Policy, Request};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;
const MAX_SECRET: usize = 2560;
const SERVICE: &str = "RustOllama.connector.oauth.v1";
const TTL: u64 = 60_000;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Denied,
    Stale,
    Expired,
    Capacity,
    Integrity,
    Random,
    Unavailable,
    Occupied,
    Missing,
    Unknown,
}
type Result<T> = std::result::Result<T, Error>;
fn bound(b: &Binding) -> Hash {
    let mut h = Sha256::new();
    h.update(b"f17-vault-binding-v1");
    b.feed(&mut h);
    h.finalize().into()
}
fn slot(b: &Binding) -> Hash {
    let mut h = Sha256::new();
    h.update(b"f17-vault-slot-v1");
    for s in [
        b.scope.owner.as_str(),
        b.scope.workspace.as_str(),
        b.scope.project.as_ref().map_or("", |p| p.as_str()),
        b.scope.conversation.as_ref().map_or("", |c| c.as_str()),
        &b.connector,
        &b.account,
    ] {
        field(&mut h, s.as_bytes());
    }
    h.finalize().into()
}
/// Journal metadata only. Never a token, authorization or proof of OS
/// presence. Restoring this from storage requires authenticated host state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reference {
    locator: Hash,
    binding: Hash,
    metadata: Hash,
    authorization: Hash,
    generation: u32,
    issued: u64,
    expires: u64,
}
impl Reference {
    pub fn locator(&self) -> Hash {
        self.locator
    }
    pub fn generation(&self) -> u32 {
        self.generation
    }
    pub fn authorization(&self) -> Hash {
        self.authorization
    }
    pub fn expires_ms(&self) -> u64 {
        self.expires
    }
    fn valid(&self) -> bool {
        [
            self.locator,
            self.binding,
            self.metadata,
            self.authorization,
        ]
        .iter()
        .all(|v| *v != [0; 32])
            && self.generation <= 128
            && self.issued < self.expires
            && self.expires - self.issued <= 86_400_000
    }
    fn matches(&self, b: &Binding, m: &Metadata) -> bool {
        self.valid()
            && b.valid()
            && m.valid()
            && self.binding == bound(b)
            && self.metadata == m.digest()
    }
    fn feed(&self, h: &mut Sha256) {
        h.update(self.locator);
        h.update(self.binding);
        h.update(self.metadata);
        h.update(self.authorization);
        h.update(self.generation.to_le_bytes());
        h.update(self.issued.to_le_bytes());
        h.update(self.expires.to_le_bytes());
    }
    fn fingerprint(&self) -> Hash {
        let mut h = Sha256::new();
        h.update(b"f17-vault-record-v1");
        self.feed(&mut h);
        h.finalize().into()
    }
    fn token_matches(&self, t: &Token) -> bool {
        self.matches(&t.binding, &t.metadata)
            && self.authorization == t.authorization
            && self.generation == t.generation
            && self.issued == t.issued
            && self.expires == t.expires
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operation {
    Park,
    Take,
    Erase,
}
/// Trusted host mapping to ai-persistence::connector_vault_journal::Intent.
/// No secrets or raw identity values; this is not an authorization grant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JournalIntent {
    pub slot: Hash,
    pub locator: Hash,
    pub record: Hash,
    pub request: Hash,
    pub operation: Operation,
    pub issued_ms: u64,
    pub deadline_ms: u64,
    pub token_expires_ms: u64,
}
pub struct Plan {
    binding: Binding,
    reference: Reference,
    operation: Operation,
    issued: u64,
    expires: u64,
    request: Request,
}
pub struct Permit {
    binding: Binding,
    reference: Reference,
    operation: Operation,
    issued: u64,
    expires: u64,
}
impl Permit {
    pub fn reference(&self) -> Reference {
        self.reference
    }
    pub(crate) fn check(&self, b: &Binding, operation: Operation, now: u64) -> Result<()> {
        if &self.binding != b || self.operation != operation || self.reference.binding != bound(b) {
            return Err(Error::Denied);
        }
        if now < self.issued || now >= self.expires {
            return Err(Error::Expired);
        }
        Ok(())
    }
}
impl Plan {
    fn new(b: &Binding, r: Reference, op: Operation, now: u64, nonce: Hash) -> Result<Self> {
        if !b.valid() || !r.valid() || r.binding != bound(b) || nonce == [0; 32] || now == 0 {
            return Err(Error::Denied);
        }
        let expires = now.checked_add(TTL).ok_or(Error::Capacity)?;
        if op != Operation::Erase && now >= r.expires {
            return Err(Error::Expired);
        }
        let expires = if op == Operation::Erase {
            expires
        } else {
            expires.min(r.expires)
        };
        let mut h = Sha256::new();
        h.update(b"f17-vault-operation-v1");
        b.feed(&mut h);
        r.feed(&mut h);
        h.update([match op {
            Operation::Park => 1,
            Operation::Take => 2,
            Operation::Erase => 3,
        }]);
        h.update(nonce);
        h.update(now.to_le_bytes());
        h.update(expires.to_le_bytes());
        Ok(Self {
            binding: b.clone(),
            reference: r,
            operation: op,
            issued: now,
            expires,
            request: Request {
                scope: b.scope.clone(),
                action: Action::Credential,
                fingerprint: h.finalize().into(),
            },
        })
    }
    pub(crate) fn park(token: &Token, b: &Binding, now: u64, authorized: bool) -> Result<Self> {
        if !authorized || &token.binding != b {
            return Err(Error::Denied);
        }
        token
            .bearer(b, &token.metadata.resource, now)
            .map_err(|_| Error::Expired)?;
        let mut locator = [0; 32];
        getrandom::fill(&mut locator).map_err(|_| Error::Random)?;
        let r = Reference {
            locator,
            binding: bound(b),
            metadata: token.metadata.digest(),
            authorization: token.authorization,
            generation: token.generation,
            issued: token.issued,
            expires: token.expires,
        };
        // Check the whole access + refresh record fits before the user
        // approves custody transfer. No chunking or plaintext fallback.
        encode(&r, token)?;
        Self::new(b, r, Operation::Park, now, locator)
    }
    pub fn take(
        b: &Binding,
        m: &Metadata,
        r: Reference,
        now: u64,
        host_verified: bool,
    ) -> Result<Self> {
        if !host_verified || !r.matches(b, m) {
            return Err(Error::Denied);
        }
        let mut nonce = [0; 32];
        getrandom::fill(&mut nonce).map_err(|_| Error::Random)?;
        Self::new(b, r, Operation::Take, now, nonce)
    }
    /// Exact old binding can be retired even if the token expired. The
    /// authoritative journal must establish this locator belongs to it.
    pub fn erase(b: &Binding, r: Reference, now: u64, host_verified: bool) -> Result<Self> {
        if !host_verified {
            return Err(Error::Denied);
        }
        let mut nonce = [0; 32];
        getrandom::fill(&mut nonce).map_err(|_| Error::Random)?;
        Self::new(b, r, Operation::Erase, now, nonce)
    }
    pub fn request(&self) -> &Request {
        &self.request
    }
    pub fn reference(&self) -> Reference {
        self.reference
    }
    pub fn journal_intent(&self) -> JournalIntent {
        JournalIntent {
            slot: slot(&self.binding),
            locator: self.reference.locator,
            record: self.reference.fingerprint(),
            request: self.request.fingerprint,
            operation: self.operation,
            issued_ms: self.issued,
            deadline_ms: self.expires,
            token_expires_ms: self.reference.expires,
        }
    }
    /// Re-evaluate the exact persisted intent with the authenticated host.
    /// Callback must read the authoritative pending row, not a stale UI
    /// projection; host holds the exclusive operation fence until settlement.
    pub fn authorize_journaled(
        self,
        policy: &Policy,
        approval: Approval,
        live: &Binding,
        now: u64,
        current: impl FnOnce(&JournalIntent) -> bool,
    ) -> Result<Permit> {
        if !current(&self.journal_intent()) {
            return Err(Error::Denied);
        }
        self.authorize(policy, approval, live, now, true)
    }
    /// Host must durably fence the exact operation/locator in its journal
    /// before granting this permit. Bool is a lab handoff, not persistence.
    pub fn authorize(
        self,
        policy: &Policy,
        approval: Approval,
        live: &Binding,
        now: u64,
        journal_fenced: bool,
    ) -> Result<Permit> {
        if !journal_fenced || &self.binding != live {
            return Err(Error::Denied);
        }
        if now < self.issued || now >= self.expires {
            return Err(Error::Expired);
        }
        super::authorize(&self.request, policy, approval, now).map_err(|_| Error::Denied)?;
        Ok(Permit {
            binding: self.binding,
            reference: self.reference,
            operation: self.operation,
            issued: now,
            expires: self.expires,
        })
    }
}
fn append(out: &mut Vec<u8>, s: &str) -> Result<()> {
    let n = u16::try_from(s.len()).map_err(|_| Error::Capacity)?;
    if out
        .len()
        .checked_add(2 + s.len())
        .is_none_or(|n| n > MAX_SECRET)
    {
        return Err(Error::Capacity);
    }
    out.extend_from_slice(&n.to_le_bytes());
    out.extend_from_slice(s.as_bytes());
    Ok(())
}
fn encode(r: &Reference, t: &Token) -> Result<Zeroizing<Vec<u8>>> {
    if !r.token_matches(t)
        || !bearer_valid(&t.access)
        || !words(&t.scopes)
        || t.scopes.iter().any(|s| !t.metadata.scopes.contains(s))
    {
        return Err(Error::Integrity);
    }
    // Reserve fixed capacity so secret bytes are not copied by realloc.
    let mut out = Zeroizing::new(Vec::with_capacity(MAX_SECRET));
    out.extend_from_slice(b"ROV1");
    out.extend_from_slice(&r.fingerprint());
    append(&mut out, &t.access)?;
    if out.len() >= MAX_SECRET {
        return Err(Error::Capacity);
    }
    out.push(t.scopes.len() as u8);
    for s in &t.scopes {
        append(&mut out, s)?;
    }
    if let Some(refresh) = &t.refresh {
        if refresh.rotation.evidence == [0; 32]
            || refresh.rotation.until < t.expires
            || refresh
                .rotation
                .until
                .checked_sub(t.issued)
                .is_none_or(|d| d > 86_400_000)
            || !text(&refresh.secret, 16384)
        {
            return Err(Error::Integrity);
        }
        if out.len() + 41 > MAX_SECRET {
            return Err(Error::Capacity);
        }
        out.push(1);
        out.extend_from_slice(&refresh.rotation.evidence);
        out.extend_from_slice(&refresh.rotation.until.to_le_bytes());
        append(&mut out, &refresh.secret)?;
    } else {
        if out.len() >= MAX_SECRET {
            return Err(Error::Capacity);
        }
        out.push(0);
    }
    Ok(out)
}
fn take_bytes<'a>(input: &mut &'a [u8], n: usize) -> Result<&'a [u8]> {
    if input.len() < n {
        return Err(Error::Integrity);
    }
    let (a, b) = input.split_at(n);
    *input = b;
    Ok(a)
}
fn take_text<'a>(input: &mut &'a [u8]) -> Result<&'a str> {
    let n = u16::from_le_bytes(
        take_bytes(input, 2)?
            .try_into()
            .map_err(|_| Error::Integrity)?,
    ) as usize;
    std::str::from_utf8(take_bytes(input, n)?).map_err(|_| Error::Integrity)
}
fn decode(r: &Reference, b: &Binding, m: &Metadata, raw: &[u8], now: u64) -> Result<Token> {
    if raw.len() > MAX_SECRET || !r.matches(b, m) {
        return Err(Error::Integrity);
    }
    if now < r.issued || now >= r.expires {
        return Err(Error::Expired);
    }
    let mut input = raw;
    if take_bytes(&mut input, 4)? != b"ROV1" || take_bytes(&mut input, 32)? != r.fingerprint() {
        return Err(Error::Integrity);
    }
    let access = take_text(&mut input)?;
    if !bearer_valid(access) {
        return Err(Error::Integrity);
    }
    let count = take_bytes(&mut input, 1)?[0] as usize;
    if count > 32 {
        return Err(Error::Capacity);
    }
    let mut scopes = Vec::with_capacity(count);
    for _ in 0..count {
        scopes.push(take_text(&mut input)?.to_owned());
    }
    if !words(&scopes) || scopes.iter().any(|s| !m.scopes.contains(s)) {
        return Err(Error::Integrity);
    }
    let refresh = match take_bytes(&mut input, 1)?[0] {
        0 => None,
        1 => {
            let evidence: Hash = take_bytes(&mut input, 32)?
                .try_into()
                .map_err(|_| Error::Integrity)?;
            let until = u64::from_le_bytes(
                take_bytes(&mut input, 8)?
                    .try_into()
                    .map_err(|_| Error::Integrity)?,
            );
            let secret = take_text(&mut input)?;
            if evidence == [0; 32]
                || until < r.expires
                || until.checked_sub(r.issued).is_none_or(|d| d > 86_400_000)
                || !text(secret, 16384)
            {
                return Err(Error::Integrity);
            }
            Some((Rotation { evidence, until }, secret))
        }
        _ => return Err(Error::Integrity),
    };
    if !input.is_empty() {
        return Err(Error::Integrity);
    }
    Ok(Token {
        binding: b.clone(),
        metadata: m.clone(),
        access: access.to_owned(),
        expires: r.expires,
        issued: r.issued,
        authorization: r.authorization,
        scopes,
        refresh: refresh.map(|(rotation, secret)| Refresh {
            rotation,
            secret: secret.to_owned(),
        }),
        generation: r.generation,
    })
}
trait Backend {
    fn read(&mut self, locator: Hash) -> Result<Option<Zeroizing<Vec<u8>>>>;
    fn write(&mut self, locator: Hash, secret: &[u8]) -> Result<()>;
    fn delete(&mut self, locator: Hash) -> Result<()>;
}
struct Engine<B> {
    backend: B,
}
impl<B: Backend> Engine<B> {
    fn put(&mut self, p: Permit, t: Token, b: &Binding, now: u64) -> Result<Reference> {
        p.check(b, Operation::Park, now)?;
        if !p.reference.token_matches(&t) {
            return Err(Error::Stale);
        }
        let raw = encode(&p.reference, &t)?;
        if self.backend.read(p.reference.locator)?.is_some() {
            return Err(Error::Occupied);
        }
        // Any error after entering OS write is ambiguous. Never retry
        // automatically or return the moved token.
        self.backend
            .write(p.reference.locator, &raw)
            .map_err(|_| Error::Unknown)?;
        let observed = self
            .backend
            .read(p.reference.locator)
            .map_err(|_| Error::Unknown)?
            .ok_or(Error::Unknown)?;
        if observed.as_slice() != raw.as_slice() {
            return Err(Error::Unknown);
        }
        Ok(p.reference)
    }
    fn take(&mut self, p: Permit, b: &Binding, m: &Metadata, now: u64) -> Result<Token> {
        p.check(b, Operation::Take, now)?;
        let raw = self
            .backend
            .read(p.reference.locator)?
            .ok_or(Error::Missing)?;
        let t = decode(&p.reference, b, m, &raw, now)?;
        // Do not return usable token unless the old OS copy is absent.
        self.backend
            .delete(p.reference.locator)
            .map_err(|_| Error::Unknown)?;
        if self
            .backend
            .read(p.reference.locator)
            .map_err(|_| Error::Unknown)?
            .is_some()
        {
            return Err(Error::Unknown);
        }
        Ok(t)
    }
    fn erase(&mut self, p: Permit, b: &Binding, now: u64) -> Result<()> {
        p.check(b, Operation::Erase, now)?;
        if self.backend.read(p.reference.locator)?.is_none() {
            return Ok(());
        }
        self.backend
            .delete(p.reference.locator)
            .map_err(|_| Error::Unknown)?;
        if self
            .backend
            .read(p.reference.locator)
            .map_err(|_| Error::Unknown)?
            .is_some()
        {
            return Err(Error::Unknown);
        }
        Ok(())
    }
}
struct OsBackend;
#[cfg(any(windows, target_os = "linux"))]
impl OsBackend {
    fn entry(locator: Hash) -> Result<keyring::Entry> {
        if locator == [0; 32] {
            return Err(Error::Integrity);
        }
        let id = locator
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<Vec<_>>()
            .join("");
        // Explicit backend, never keyring's global default/mock builder.
        #[cfg(windows)]
        let credential = keyring::windows::WinCredential::new_with_target(None, SERVICE, &id)
            .map_err(|_| Error::Unavailable)?;
        #[cfg(target_os = "linux")]
        let credential =
            keyring::secret_service::SsCredential::new_with_target(Some("default"), SERVICE, &id)
                .map_err(|_| Error::Unavailable)?;
        Ok(keyring::Entry::new_with_credential(Box::new(credential)))
    }
}
impl Backend for OsBackend {
    fn read(&mut self, locator: Hash) -> Result<Option<Zeroizing<Vec<u8>>>> {
        #[cfg(any(windows, target_os = "linux"))]
        {
            match Self::entry(locator)?.get_secret() {
                Ok(bytes) => {
                    let secret = Zeroizing::new(bytes);
                    if secret.len() > MAX_SECRET {
                        return Err(Error::Capacity);
                    }
                    Ok(Some(secret))
                }
                Err(keyring::Error::NoEntry) => Ok(None),
                Err(_) => Err(Error::Unavailable),
            }
        }
        #[cfg(not(any(windows, target_os = "linux")))]
        {
            let _ = locator;
            Err(Error::Unavailable)
        }
    }
    fn write(&mut self, locator: Hash, secret: &[u8]) -> Result<()> {
        #[cfg(any(windows, target_os = "linux"))]
        {
            if secret.len() > MAX_SECRET {
                return Err(Error::Capacity);
            }
            Self::entry(locator)?
                .set_secret(secret)
                .map_err(|_| Error::Unavailable)
        }
        #[cfg(not(any(windows, target_os = "linux")))]
        {
            let _ = (locator, secret);
            Err(Error::Unavailable)
        }
    }
    fn delete(&mut self, locator: Hash) -> Result<()> {
        #[cfg(any(windows, target_os = "linux"))]
        {
            Self::entry(locator)?
                .delete_credential()
                .map_err(|_| Error::Unavailable)
        }
        #[cfg(not(any(windows, target_os = "linux")))]
        {
            let _ = locator;
            Err(Error::Unavailable)
        }
    }
}
/// Explicit OS-only backend. Must run on a dedicated blocking host worker
/// with exclusive principal custody. keyring Windows uses enterprise
/// persistence; deny unless host verifies local-only/non-roaming policy.
/// Linux must have a private persistent non-synced Secret Service collection.
/// No portable persistence policy is inferred from OS name.
pub struct Vault {
    engine: Engine<OsBackend>,
}
impl Vault {
    pub fn open(
        host_verified_principal: bool,
        host_verified_private_nonroaming_store: bool,
    ) -> Result<Self> {
        if !host_verified_principal || !host_verified_private_nonroaming_store {
            return Err(Error::Denied);
        }
        if !cfg!(any(windows, target_os = "linux")) {
            return Err(Error::Unavailable);
        }
        Ok(Self {
            engine: Engine { backend: OsBackend },
        })
    }
    pub(crate) fn put(&mut self, p: Permit, t: Token, b: &Binding, now: u64) -> Result<Reference> {
        self.engine.put(p, t, b, now)
    }
    pub(crate) fn take(&mut self, p: Permit, b: &Binding, m: &Metadata, now: u64) -> Result<Token> {
        self.engine.take(p, b, m, now)
    }
    /// Local erasure only. Never claims issuer revocation or secure
    /// deletion from OS backups, snapshots, roaming or memory copies.
    pub fn erase(&mut self, p: Permit, b: &Binding, now: u64) -> Result<()> {
        self.engine.erase(p, b, now)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use crate::{Decision, Rule, Scope};
    use ai_domain::{ConversationId, OwnerId, WorkspaceId};
    use std::collections::BTreeMap;
    #[derive(Default)]
    struct Mock {
        records: BTreeMap<Hash, Zeroizing<Vec<u8>>>,
        fail_write: bool,
        fail_delete: bool,
    }
    impl Backend for Mock {
        fn read(&mut self, l: Hash) -> Result<Option<Zeroizing<Vec<u8>>>> {
            Ok(self.records.get(&l).map(|v| Zeroizing::new(v.to_vec())))
        }
        fn write(&mut self, l: Hash, s: &[u8]) -> Result<()> {
            self.records.insert(l, Zeroizing::new(s.to_vec()));
            if self.fail_write {
                Err(Error::Unavailable)
            } else {
                Ok(())
            }
        }
        fn delete(&mut self, l: Hash) -> Result<()> {
            self.records.remove(&l);
            if self.fail_delete {
                Err(Error::Unavailable)
            } else {
                Ok(())
            }
        }
    }
    fn token() -> Token {
        let b = Binding {
            scope: Scope {
                owner: OwnerId::parse("owner").unwrap(),
                workspace: WorkspaceId::parse("ws").unwrap(),
                project: None,
                conversation: Some(ConversationId::parse("chat").unwrap()),
            },
            connector: "example".into(),
            account: "account".into(),
            manifest: [1; 32],
            account_epoch: 1,
            policy_revision: 1,
        };
        let m = Metadata {
            resource: "https://example.com/mcp".into(),
            issuer: "https://auth.example.com".into(),
            authorization: "https://auth.example.com/authorize".into(),
            token: "https://auth.example.com/token".into(),
            client_id: "client".into(),
            scopes: vec!["tools:read".into()],
            iss_required: false,
            evidence: [2; 32],
            revocation: None,
        };
        Token {
            binding: b,
            metadata: m,
            access: "fixture-access".into(),
            expires: 60_000,
            issued: 1,
            authorization: [3; 32],
            scopes: vec!["tools:read".into()],
            refresh: Some(Refresh {
                rotation: Rotation {
                    evidence: [4; 32],
                    until: 80_000,
                },
                secret: "fixture-refresh".into(),
            }),
            generation: 2,
        }
    }
    fn permit(p: Plan, b: &Binding, now: u64) -> Permit {
        let policy = Policy::new(vec![Rule {
            scope: b.scope.clone(),
            action: Action::Credential,
            decision: Decision::Ask,
            fingerprint: Some(p.request().fingerprint),
        }]);
        let a = policy.approve(p.request(), now, now + 1000).unwrap();
        p.authorize(&policy, a, b, now, true).unwrap()
    }
    #[test]
    fn exact_record_roundtrip_and_single_take() {
        let t = token();
        let b = t.binding.clone();
        let m = t.metadata.clone();
        let mut e = Engine {
            backend: Mock::default(),
        };
        let p = permit(Plan::park(&t, &b, 2, true).unwrap(), &b, 2);
        let r = e.put(p, t, &b, 2).unwrap();
        assert_eq!(r.generation(), 2);
        let t = e
            .take(
                permit(Plan::take(&b, &m, r, 3, true).unwrap(), &b, 3),
                &b,
                &m,
                3,
            )
            .unwrap();
        assert_eq!(t.bearer(&b, m.resource(), 3).unwrap(), "fixture-access");
        assert_eq!(t.refresh_until(), Some(80_000));
        assert!(matches!(
            e.take(
                permit(Plan::take(&b, &m, r, 4, true).unwrap(), &b, 4),
                &b,
                &m,
                4
            ),
            Err(Error::Missing)
        ));
    }
    #[test]
    fn scope_metadata_and_expiry_are_exact() {
        let t = token();
        let b = t.binding.clone();
        let m = t.metadata.clone();
        let p = Plan::park(&t, &b, 2, true).unwrap();
        let r = p.reference();
        let mut wrong = b.clone();
        wrong.account_epoch += 1;
        assert!(Plan::take(&wrong, &m, r, 3, true).is_err());
        let mut changed = m.clone();
        changed.evidence = [8; 32];
        assert!(Plan::take(&b, &changed, r, 3, true).is_err());
        assert!(Plan::take(&b, &m, r, 60_000, true).is_err());
        assert!(Plan::erase(&b, r, 60_000, true).is_ok());
    }
    #[test]
    fn ambiguous_write_and_delete_never_return_token() {
        let t = token();
        let b = t.binding.clone();
        let m = t.metadata.clone();
        let mut e = Engine {
            backend: Mock {
                fail_write: true,
                ..Default::default()
            },
        };
        let p = Plan::park(&t, &b, 2, true).unwrap();
        let r = p.reference();
        assert_eq!(e.put(permit(p, &b, 2), t, &b, 2), Err(Error::Unknown));
        e.backend.fail_delete = true;
        assert!(matches!(
            e.take(
                permit(Plan::take(&b, &m, r, 3, true).unwrap(), &b, 3),
                &b,
                &m,
                3
            ),
            Err(Error::Unknown)
        ));
        assert!(e.backend.records.is_empty());
    }
    #[test]
    fn oversized_and_corrupt_records_denied() {
        let mut t = token();
        let b = t.binding.clone();
        t.access = "a".repeat(2560);
        assert!(matches!(Plan::park(&t, &b, 2, true), Err(Error::Capacity)));
        let t = token();
        let b = t.binding.clone();
        let m = t.metadata.clone();
        let p = Plan::park(&t, &b, 2, true).unwrap();
        let r = p.reference();
        let mut e = Engine {
            backend: Mock::default(),
        };
        e.put(permit(p, &b, 2), t, &b, 2).unwrap();
        e.backend.records.get_mut(&r.locator()).unwrap()[0] = 0;
        assert!(matches!(
            e.take(
                permit(Plan::take(&b, &m, r, 3, true).unwrap(), &b, 3),
                &b,
                &m,
                3
            ),
            Err(Error::Integrity)
        ));
    }
    #[test]
    fn erase_is_local_and_needs_exact_approval() {
        let t = token();
        let b = t.binding.clone();
        let mut e = Engine {
            backend: Mock::default(),
        };
        let p = Plan::park(&t, &b, 2, true).unwrap();
        let r = e.put(permit(p, &b, 2), t, &b, 2).unwrap();
        let p = Plan::erase(&b, r, 70_000, true).unwrap();
        let policy = Policy::new(vec![Rule {
            scope: b.scope.clone(),
            action: Action::Credential,
            decision: Decision::Ask,
            fingerprint: Some(p.request().fingerprint),
        }]);
        let a = policy.approve(p.request(), 70_000, 71_000).unwrap();
        assert!(matches!(
            p.authorize(&policy, a, &b, 70_000, false),
            Err(Error::Denied)
        ));
        e.erase(
            permit(Plan::erase(&b, r, 70_000, true).unwrap(), &b, 70_000),
            &b,
            70_000,
        )
        .unwrap();
        assert!(e.backend.records.is_empty());
        assert!(Vault::open(true, false).is_err());
    }
}
