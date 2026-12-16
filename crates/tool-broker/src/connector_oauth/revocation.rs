//! RFC 7009, explicitly advertised public-client endpoint only.
//! Separate local disconnect from remote acknowledgement. No retry,
//! no claim that downstream resource servers have invalidated access.
use super::{Binding, Error, Hash, Token, authorize, field, form};
use crate::{Action, Approval, Policy, Request};
use sha2::{Digest, Sha256};

const WINDOW: u64 = 300_000;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Refresh,
    Access,
}
impl Kind {
    fn hint(self) -> &'static str {
        match self {
            Self::Refresh => "refresh_token",
            Self::Access => "access_token",
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Pending,
    InFlight,
    Acknowledged,
    NotSent,
    Unknown,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    pub kind: Kind,
    pub outcome: Outcome,
}
struct Item {
    kind: Kind,
    secret: Option<String>,
    outcome: Outcome,
}
pub struct Batch {
    binding: Binding,
    endpoint: String,
    client_id: String,
    metadata: Hash,
    authorization: Hash,
    nonce: Hash,
    issued: u64,
    expires: u64,
    last: u64,
    items: Vec<Item>,
    pending: Option<(usize, Hash)>,
}
/// Linear, intentionally not Debug/Clone/Serialize. Only restricted HTTP
/// adapter can inspect body or create a correlated transport receipt.
pub struct Attempt {
    binding: Binding,
    batch: Hash,
    endpoint: String,
    #[cfg_attr(not(any(feature = "mcp-http-lab", test)), allow(dead_code))]
    body: String,
    request: Request,
    issued: u64,
    expires: u64,
    kind: Kind,
}
pub struct Receipt {
    request: Hash,
    kind: Kind,
    outcome: Outcome,
}
impl Attempt {
    pub fn batch_id(&self) -> Hash {
        self.batch
    }
    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }
    pub fn request(&self) -> &Request {
        &self.request
    }
    pub fn kind(&self) -> Kind {
        self.kind
    }
    pub fn check(&self, retired: &Binding, now: u64) -> Result<(), Error> {
        if retired != &self.binding {
            return Err(Error::Stale);
        }
        if now < self.issued || now >= self.expires {
            return Err(Error::Expired);
        }
        Ok(())
    }
    #[cfg(feature = "mcp-http-lab")]
    pub(crate) fn body(&self) -> &[u8] {
        self.body.as_bytes()
    }
    // Reading body in test also exercises non-HTTP builds.
    #[cfg(test)]
    fn test_body(&self) -> &str {
        &self.body
    }
    #[cfg(any(feature = "mcp-http-lab", test))]
    pub(crate) fn receipt(self, outcome: Outcome) -> Receipt {
        Receipt {
            request: self.request.fingerprint,
            kind: self.kind,
            outcome,
        }
    }
}
impl Batch {
    pub(super) fn new(token: Token, now: u64) -> Result<Option<Self>, Error> {
        let Some(endpoint) = token.metadata.revocation.clone() else {
            return Ok(None);
        };
        if now < token.issued {
            return Err(Error::Stale);
        }
        let expires = now.checked_add(WINDOW).ok_or(Error::Capacity)?;
        let mut nonce = [0; 32];
        getrandom::fill(&mut nonce).map_err(|_| Error::Random)?;
        if nonce == [0; 32] {
            return Err(Error::Random);
        }
        let metadata = token.metadata.digest();
        let mut items = Vec::new();
        // Revoke refresh first, then access independently. An HTTP 200 on
        // either item is not proof of revocation of the other.
        if let Some(refresh) = token.refresh {
            items.push(Item {
                kind: Kind::Refresh,
                secret: Some(refresh.secret),
                outcome: Outcome::Pending,
            });
        }
        items.push(Item {
            kind: Kind::Access,
            secret: Some(token.access),
            outcome: Outcome::Pending,
        });
        Ok(Some(Self {
            binding: token.binding,
            endpoint,
            client_id: token.metadata.client_id,
            metadata,
            authorization: token.authorization,
            nonce,
            issued: now,
            expires,
            last: now,
            items,
            pending: None,
        }))
    }
    pub fn id(&self) -> Hash {
        self.nonce
    }
    pub(super) fn binding(&self) -> &Binding {
        &self.binding
    }
    pub(super) fn settled(&self) -> bool {
        self.pending.is_none()
            && self.items.iter().all(|i| {
                matches!(
                    i.outcome,
                    Outcome::Acknowledged | Outcome::NotSent | Outcome::Unknown
                )
            })
    }
    pub(super) fn acknowledged(&self) -> bool {
        self.settled()
            && self
                .items
                .iter()
                .all(|i| i.outcome == Outcome::Acknowledged)
    }
    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }
    pub fn statuses(&self) -> Vec<Status> {
        self.items
            .iter()
            .map(|i| Status {
                kind: i.kind,
                outcome: i.outcome,
            })
            .collect()
    }
    fn check(&self, retired: &Binding, now: u64) -> Result<(), Error> {
        if retired != &self.binding {
            return Err(Error::Stale);
        }
        if now < self.last || now >= self.expires {
            return Err(Error::Expired);
        }
        Ok(())
    }
    fn intent(&self, index: usize) -> Request {
        let mut h = Sha256::new();
        h.update(b"f17-oauth-revoke-v1");
        self.binding.feed(&mut h);
        h.update(self.metadata);
        h.update(self.authorization);
        h.update(self.nonce);
        field(&mut h, self.endpoint.as_bytes());
        field(&mut h, self.client_id.as_bytes());
        h.update(self.issued.to_le_bytes());
        h.update(self.expires.to_le_bytes());
        h.update([match self.items[index].kind {
            Kind::Refresh => 1,
            Kind::Access => 2,
        }]);
        Request {
            scope: self.binding.scope.clone(),
            action: Action::Credential,
            fingerprint: h.finalize().into(),
        }
    }
    pub fn next(&self, retired: &Binding, now: u64) -> Result<Option<(Kind, Request)>, Error> {
        self.check(retired, now)?;
        if self.pending.is_some() {
            return Err(Error::Stale);
        }
        Ok(self
            .items
            .iter()
            .position(|i| i.outcome == Outcome::Pending)
            .map(|index| (self.items[index].kind, self.intent(index))))
    }
    pub fn authorize_next(
        &mut self,
        retired: &Binding,
        policy: &Policy,
        approval: Approval,
        now: u64,
        still_retired: bool,
    ) -> Result<Attempt, Error> {
        if !still_retired {
            return Err(Error::Denied);
        }
        let (kind, request) = self.next(retired, now)?.ok_or(Error::Stale)?;
        authorize(&request, policy, approval, now)?;
        let index = self
            .items
            .iter()
            .position(|i| i.outcome == Outcome::Pending)
            .ok_or(Error::Stale)?;
        let secret = self.items[index].secret.take().ok_or(Error::Stale)?;
        let body = form(&[
            ("token", &secret),
            ("token_type_hint", kind.hint()),
            ("client_id", &self.client_id),
        ]);
        self.items[index].outcome = Outcome::InFlight;
        self.pending = Some((index, request.fingerprint));
        self.last = now;
        Ok(Attempt {
            binding: self.binding.clone(),
            batch: self.nonce,
            endpoint: self.endpoint.clone(),
            body,
            request,
            issued: now,
            expires: self.expires,
            kind,
        })
    }
    /// Only exact restricted-adapter receipt settles the outstanding step.
    pub fn finish(&mut self, receipt: Receipt, now: u64) -> Result<(), Error> {
        let (index, request) = self.pending.ok_or(Error::Stale)?;
        if now < self.last
            || request != receipt.request
            || self.items[index].kind != receipt.kind
            || !matches!(
                receipt.outcome,
                Outcome::Acknowledged | Outcome::NotSent | Outcome::Unknown
            )
        {
            return Err(Error::Stale);
        }
        self.items[index].outcome = if now >= self.expires {
            Outcome::Unknown
        } else {
            receipt.outcome
        };
        self.pending = None;
        self.last = now;
        Ok(())
    }
    /// Lost adapter or cancelled UI: do not replay a possibly sent token.
    pub fn abandon(&mut self, now: u64) -> Result<(), Error> {
        if now < self.last {
            return Err(Error::Stale);
        }
        if let Some((index, _)) = self.pending.take() {
            self.items[index].outcome = Outcome::Unknown;
        }
        for item in &mut self.items {
            if item.outcome == Outcome::Pending {
                item.secret = None;
                item.outcome = Outcome::NotSent;
            }
        }
        self.last = now;
        Ok(())
    }
}
#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use crate::{Decision, Rule, Scope};
    use ai_domain::{ConversationId, OwnerId, WorkspaceId};
    fn binding() -> Binding {
        Binding {
            scope: Scope {
                owner: OwnerId::parse("a").unwrap(),
                workspace: WorkspaceId::parse("w").unwrap(),
                project: None,
                conversation: Some(ConversationId::parse("c").unwrap()),
            },
            connector: "test".into(),
            account: "account".into(),
            manifest: [1; 32],
            account_epoch: 1,
            policy_revision: 1,
        }
    }
    fn batch() -> Batch {
        Batch {
            binding: binding(),
            endpoint: "https://example.com/revoke".into(),
            client_id: "public".into(),
            metadata: [1; 32],
            authorization: [2; 32],
            nonce: [3; 32],
            issued: 1,
            expires: 100,
            last: 1,
            items: vec![
                Item {
                    kind: Kind::Refresh,
                    secret: Some("refresh+secret".into()),
                    outcome: Outcome::Pending,
                },
                Item {
                    kind: Kind::Access,
                    secret: Some("access-secret".into()),
                    outcome: Outcome::Pending,
                },
            ],
            pending: None,
        }
    }
    fn approval(r: &Request) -> (Policy, Approval) {
        let p = Policy::new(vec![Rule {
            scope: r.scope.clone(),
            action: r.action,
            decision: Decision::Ask,
            fingerprint: Some(r.fingerprint),
        }]);
        let a = p.approve(r, 2, 90).unwrap();
        (p, a)
    }
    #[test]
    fn refresh_and_access_require_distinct_review_and_receipts() {
        let mut b = batch();
        let live = binding();
        let (kind, r) = b.next(&live, 2).unwrap().unwrap();
        assert_eq!(kind, Kind::Refresh);
        let (p, a) = approval(&r);
        let t = b.authorize_next(&live, &p, a, 2, true).unwrap();
        assert!(t.test_body().contains("token=refresh%2Bsecret"));
        assert!(t.test_body().contains("token_type_hint=refresh_token"));
        assert!(b.next(&live, 3).is_err());
        b.finish(t.receipt(Outcome::Acknowledged), 3).unwrap();
        let (kind, r2) = b.next(&live, 4).unwrap().unwrap();
        assert_eq!(kind, Kind::Access);
        assert_ne!(r.fingerprint, r2.fingerprint);
        let (p, a) = approval(&r);
        assert!(b.authorize_next(&live, &p, a, 4, true).is_err());
        let (p, a) = approval(&r2);
        let t = b.authorize_next(&live, &p, a, 4, true).unwrap();
        b.finish(t.receipt(Outcome::Unknown), 5).unwrap();
        assert_eq!(
            b.statuses().iter().map(|s| s.outcome).collect::<Vec<_>>(),
            vec![Outcome::Acknowledged, Outcome::Unknown]
        );
        assert!(b.next(&live, 6).unwrap().is_none());
    }
    #[test]
    fn reconnect_expiry_and_lost_attempt_fail_closed() {
        let mut b = batch();
        let live = binding();
        let mut other = live.clone();
        other.account_epoch = 2;
        assert!(b.next(&other, 2).is_err());
        assert!(b.next(&live, 100).is_err());
        let (_, r) = b.next(&live, 2).unwrap().unwrap();
        let (p, a) = approval(&r);
        assert!(b.authorize_next(&live, &p, a, 2, false).is_err());
        let (p, a) = approval(&r);
        let t = b.authorize_next(&live, &p, a, 2, true).unwrap();
        b.abandon(3).unwrap();
        assert!(b.finish(t.receipt(Outcome::Acknowledged), 4).is_err());
        assert_eq!(
            b.statuses().iter().map(|s| s.outcome).collect::<Vec<_>>(),
            vec![Outcome::Unknown, Outcome::NotSent]
        );
    }
}
