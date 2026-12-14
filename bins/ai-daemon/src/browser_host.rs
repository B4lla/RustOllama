//! Trusted Linux host registry over the existing OS principal and catalog.
//! No wire deserialization, network access, model launch or persisted content.
//! The caller serializes access under the daemon's conversation/run lease.
use ai_context_engine::browser_session::BrowserContext;
use ai_context_engine::{Binding, Budget, Item};
use ai_domain::SessionId;
use ai_persistence::{BrowserSessionScope, Instance, StoreError};
use ai_tool_broker::Scope;
use ai_tool_broker::web_policy::browser::reviewed::workbench::Workbench;
use std::{
    collections::BTreeMap,
    io,
    sync::atomic::{AtomicU64, Ordering},
};

const MAX_SESSIONS: usize = 8;
static NEXT_GENERATION: AtomicU64 = AtomicU64::new(1);
const IDLE_MS: u64 = 10 * 60 * 1000;

fn rejected() -> io::Error {
    io::Error::other("browser session unavailable")
}
fn store(_: StoreError) -> io::Error {
    rejected()
}
fn scope(row: &BrowserSessionScope) -> Scope {
    Scope {
        owner: row.owner.clone(),
        workspace: row.workspace.clone(),
        project: Some(row.project.clone()),
        conversation: Some(row.conversation.clone()),
    }
}

struct Entry {
    uid: u32,
    row: BrowserSessionScope,
    scope: Scope,
    browser: Workbench,
    context: BrowserContext,
    last_used: u64,
    model: Option<u64>,
    revoked: bool,
    rpc_sequence: u64,
}

/// Opaque in-process handle, not a bearer grant. Access always re-resolves
/// the OS principal and exact catalog session, including revocation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionHandle(u64);
impl SessionHandle {
    pub(crate) fn from_wire(value: u64) -> Self {
        Self(value)
    }
    pub(crate) fn wire(self) -> u64 {
        self.0
    }
}

/// Retained while the actual supervised runtime may still use the context.
/// Closing or expiry cannot silently erase the active model's lease.
#[derive(Debug, PartialEq, Eq)]
pub struct ModelLease {
    session: SessionHandle,
    generation: u64,
}

#[derive(Default)]
pub struct BrowserHost {
    entries: BTreeMap<u64, Entry>,
    clock: u64,
}

impl BrowserHost {
    fn advance(&mut self, now: u64) -> io::Result<()> {
        if now < self.clock {
            return Err(rejected());
        }
        self.clock = now;
        self.entries.retain(|_, entry| {
            entry.model.is_some()
                || (!entry.revoked && now.saturating_sub(entry.last_used) < IDLE_MS)
        });
        Ok(())
    }

    fn generation() -> io::Result<u64> {
        NEXT_GENERATION
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
            .map_err(|_| rejected())
    }

    /// The UID comes from the authenticated peer (or local OS identity),
    /// never from JSON. The durable session must be live and project-bound.
    pub async fn open(
        &mut self,
        db: &Instance,
        uid: u32,
        session: &SessionId,
        binding: Binding,
        budget: Budget,
        initial: Vec<Item>,
        now: u64,
    ) -> io::Result<SessionHandle> {
        self.advance(now)?;
        let row = db
            .browser_session_scope(uid, session)
            .await
            .map_err(store)?
            .ok_or_else(rejected)?;
        let scope = scope(&row);
        if self.entries.len() >= MAX_SESSIONS || self.entries.values().any(|e| e.scope == scope) {
            return Err(rejected());
        }
        let context = BrowserContext::new(scope.clone(), binding, budget, initial)?;
        let id = Self::generation()?;
        self.entries.insert(
            id,
            Entry {
                uid,
                row,
                scope: scope.clone(),
                browser: Workbench::new(scope),
                context,
                last_used: now,
                model: None,
                revoked: false,
                rpc_sequence: 1,
            },
        );
        Ok(SessionHandle(id))
    }

    async fn checked(
        &mut self,
        db: &Instance,
        uid: u32,
        handle: SessionHandle,
        now: u64,
    ) -> io::Result<&mut Entry> {
        self.advance(now)?;
        let entry = self.entries.get_mut(&handle.0).ok_or_else(rejected)?;
        if entry.uid != uid || entry.revoked {
            return Err(rejected());
        }
        let current = db.browser_session_scope(uid, &entry.row.session).await;
        if !matches!(current, Ok(Some(ref row)) if *row == entry.row) {
            // Fail closed on storage uncertainty. Retain active leases so the
            // supervisor can stop and acknowledge the exact model.
            entry.revoked = true;
            return Err(rejected());
        }
        entry.last_used = now;
        Ok(entry)
    }

    /// Trusted workbench adapter; no arbitrary commands from IPC.
    pub async fn with_idle<T>(
        &mut self,
        db: &Instance,
        uid: u32,
        handle: SessionHandle,
        now: u64,
        apply: impl FnOnce(&mut Workbench, &mut BrowserContext, &Scope) -> io::Result<T>,
    ) -> io::Result<T> {
        let entry = self.checked(db, uid, handle, now).await?;
        if entry.model.is_some() {
            return Err(rejected());
        }
        apply(&mut entry.browser, &mut entry.context, &entry.scope)
    }

    /// One RPC is serialized under the registry. Gaps are allowed after
    /// timeout; duplicate or regressing sequence numbers cannot mutate.
    pub(crate) async fn with_rpc<T>(
        &mut self,
        db: &Instance,
        uid: u32,
        handle: SessionHandle,
        now: u64,
        sequence: u64,
        apply: impl FnOnce(&mut Workbench, &mut BrowserContext, &Scope) -> io::Result<T>,
    ) -> io::Result<T> {
        let entry = self.checked(db, uid, handle, now).await?;
        if entry.model.is_some() || sequence <= entry.rpc_sequence {
            return Err(rejected());
        }
        entry.rpc_sequence = sequence;
        apply(&mut entry.browser, &mut entry.context, &entry.scope)
    }

    pub async fn begin_model(
        &mut self,
        db: &Instance,
        uid: u32,
        handle: SessionHandle,
        now: u64,
    ) -> io::Result<ModelLease> {
        let generation = Self::generation()?;
        let entry = self.checked(db, uid, handle, now).await?;
        if entry.model.is_some() {
            return Err(rejected());
        }
        entry.model = Some(generation);
        Ok(ModelLease {
            session: handle,
            generation,
        })
    }

    /// Re-check scope before inference. The returned borrow cannot outlive
    /// the host registry and does not authorize an external provider.
    pub async fn model_context(
        &mut self,
        db: &Instance,
        uid: u32,
        lease: &ModelLease,
        now: u64,
    ) -> io::Result<&BrowserContext> {
        let entry = self.checked(db, uid, lease.session, now).await?;
        if entry.model != Some(lease.generation) {
            return Err(rejected());
        }
        Ok(&entry.context)
    }

    /// Trusted supervisor calls only after actual stop/drain confirmation,
    /// even if the underlying catalog session was revoked. Not a wire action.
    pub fn finish_model(&mut self, lease: &ModelLease, now: u64) -> io::Result<()> {
        self.advance(now)?;
        let entry = self
            .entries
            .get_mut(&lease.session.0)
            .ok_or_else(rejected)?;
        if entry.model != Some(lease.generation) {
            return Err(rejected());
        }
        entry.model = None;
        entry.last_used = now;
        if entry.revoked {
            self.entries.remove(&lease.session.0);
        }
        Ok(())
    }

    pub async fn close(
        &mut self,
        db: &Instance,
        uid: u32,
        handle: SessionHandle,
        now: u64,
    ) -> io::Result<()> {
        let entry = self.checked(db, uid, handle, now).await?;
        if entry.model.is_some() {
            return Err(rejected());
        }
        self.entries.remove(&handle.0);
        Ok(())
    }

    /// Trusted supervisor can recheck the active model before dispatch or
    /// on a revocation event. False means stop the exact runner; do not
    /// release the lease until its stop/drain is confirmed.
    pub async fn model_live(
        &mut self,
        db: &Instance,
        uid: u32,
        lease: &ModelLease,
        now: u64,
    ) -> bool {
        self.model_context(db, uid, lease, now).await.is_ok()
    }

    /// A scheduler may reap only idle sessions; active ones retain their
    /// runtime lease until the supervisor confirms completion.
    pub fn expire_idle(&mut self, now: u64) -> io::Result<usize> {
        let before = self.entries.len();
        self.advance(now)?;
        Ok(before - self.entries.len())
    }
}
