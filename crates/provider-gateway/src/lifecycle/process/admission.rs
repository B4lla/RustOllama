//! Durable start transaction for a new Codex child. The laboratory Pool,
//! Book and Process APIs remain available, but this is the composed route.
//! No credential custody, broker implementation, or automatic account fallback.
use super::{Error, LaunchReview, Prepared, Process, auth_tree::Tree, bootstrap};
use crate::lifecycle::{
    AccessReview, Admission, Lease, Observation, Pool, Start, State, Surface,
    sessions::{Book, ResumeReview, Segment},
};
use crate::{
    Negotiated,
    codex::{
        self,
        checkpoint::Anchor,
        profile_journal::{AnchorStore, Error as JournalError, Journal, SelectionReview},
    },
};
use ai_domain::EvidenceId;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    Process(Error),
    Journal(JournalError),
    ReuseRequired,
}
impl From<Error> for Failure {
    fn from(e: Error) -> Self {
        Self::Process(e)
    }
}
impl From<JournalError> for Failure {
    fn from(e: JournalError) -> Self {
        Self::Journal(e)
    }
}

/// Fresh principal/registry/broker review. Implementations must verify the
/// exact credential generation, binding, requested run, effective policy
/// and zero-cost official subscription. No default allow, no IPC flags.
pub trait Authority {
    fn revalidate(
        &mut self,
        selection: &SelectionReview,
        segment: &Segment,
        access: &AccessReview,
        now: u64,
    ) -> Result<(), Error>;
}

/// Non-clone permit, tied to the exact published journal hold and Pool
/// start. An unused or failed permit leaves its durable hold for recovery.
pub struct Reservation {
    start: Start,
    anchor: Anchor,
    selection: SelectionReview,
    segment: Segment,
    access: AccessReview,
    negotiated: Negotiated,
}
impl Reservation {
    pub fn start(&self) -> &Start {
        &self.start
    }
    pub fn anchor(&self) -> Anchor {
        self.anchor
    }
    pub fn generation(&self) -> u64 {
        self.selection.generation
    }

    fn check(
        &self,
        journal: &Journal,
        store: &mut impl AnchorStore,
        authority: &mut impl Authority,
        now: u64,
    ) -> Result<(), Error> {
        if now >= self.start.deadline_ms {
            return Err(Error::Timeout);
        }
        self.access.check(
            &self.segment.thread,
            &self.selection.snapshot,
            &self.negotiated,
            now,
            true,
        )?;
        journal
            .check_reserved_start(store, self.anchor, now, &self.selection, &self.segment)
            .map_err(|_| Error::Review)?;
        authority.revalidate(&self.selection, &self.segment, &self.access, now)?;
        // External review may have taken time or observed a different
        // registry head. Do not ignore local publication after it.
        journal
            .check_reserved_start(store, self.anchor, now, &self.selection, &self.segment)
            .map_err(|_| Error::Review)
    }

    fn launch_inner(
        self,
        pool: &mut Pool,
        prepared: Prepared,
        review: LaunchReview,
        journal: &Journal,
        store: &mut impl AnchorStore,
        authority: &mut impl Authority,
        tree: Tree,
        clock: impl FnOnce() -> u64,
    ) -> Result<StartingProcess, Failure> {
        if prepared.start != self.start {
            return Err(Error::Review.into());
        }
        let worker = pool.worker(self.start.worker).map_err(Error::from)?;
        if worker.thread != self.segment.thread
            || worker.review != self.access
            || !matches!(&worker.state, State::Starting(s) if s == &self.start)
        {
            return Err(Error::State.into());
        }
        let process = Process::launch_tree_checked(
            pool,
            prepared,
            review,
            &self.selection.snapshot,
            &self.negotiated,
            tree,
            || {
                let now = clock();
                self.check(journal, store, authority, now)?;
                Ok(now)
            },
        )?;
        Ok(StartingProcess {
            process,
            reservation: self,
        })
    }

    #[cfg(target_os = "linux")]
    pub fn launch_with_cgroup(
        self,
        pool: &mut Pool,
        prepared: Prepared,
        review: LaunchReview,
        journal: &Journal,
        store: &mut impl AnchorStore,
        authority: &mut impl Authority,
        group: super::cgroup::Group,
        clock: impl FnOnce() -> u64,
    ) -> Result<StartingProcess, Failure> {
        if !group.has_gate() {
            return Err(Error::Review.into());
        }
        self.launch_inner(
            pool,
            prepared,
            review,
            journal,
            store,
            authority,
            Tree::with_group(group),
            clock,
        )
    }

    #[cfg(windows)]
    pub fn launch_with_job(
        self,
        pool: &mut Pool,
        prepared: Prepared,
        review: LaunchReview,
        journal: &Journal,
        store: &mut impl AnchorStore,
        authority: &mut impl Authority,
        job: super::job::Group,
        clock: impl FnOnce() -> u64,
    ) -> Result<StartingProcess, Failure> {
        if !job.has_gate() {
            return Err(Error::Review.into());
        }
        self.launch_inner(
            pool,
            prepared,
            review,
            journal,
            store,
            authority,
            Tree::with_job(job),
            clock,
        )
    }
}

/// Stage a new worker in bounded metadata copies, publish the durable
/// claim, then replace the live Pool and Book. A failed CAS leaves no
/// new live worker; the journal may still hold the uncertain reservation.
/// This never authorizes reuse of an existing parked process.
pub fn reserve_new(
    pool: &mut Pool,
    book: &mut Book,
    journal: &mut Journal,
    store: &mut impl AnchorStore,
    authority: &mut impl Authority,
    now: u64,
    segment: Segment,
    selection: SelectionReview,
    access: AccessReview,
    negotiated: Negotiated,
    resume: Option<ResumeReview>,
) -> Result<Reservation, Failure> {
    pool.advance(now).map_err(Error::from)?;
    journal.require_published(store)?;
    let binding = segment.thread.binding();
    if access.surface != Surface::CodexAppServer
        || &access.binding != binding
        || binding.selection().account != selection.snapshot.key
        || binding.selection().scope != selection.scope
        || access.profile_root != selection.profile
        || access.native_identity != selection.identity
        || access.release != selection.release
        || access.policy_revision != selection.policy
        || segment.policy_revision != selection.policy
        || access.evidence == selection.evidence
        || !selection.confirmed
        || now >= selection.expires_ms
    {
        return Err(Error::Review.into());
    }
    if resume
        .as_ref()
        .is_some_and(|r| r.evidence == access.evidence || r.evidence == selection.evidence)
    {
        return Err(Error::Review.into());
    }
    let previous = resume.as_ref().map(|r| r.native.checkpoint);
    let mut next_pool = pool.stage();
    let mut next_book = book.stage();
    let admission = next_book
        .admit(
            &mut next_pool,
            now,
            &segment,
            selection.run.clone(),
            access.clone(),
            &selection.snapshot,
            &negotiated,
            resume,
            true,
        )
        .map_err(Error::from)?;
    let Admission::Start(start) = admission else {
        return Err(Failure::ReuseRequired);
    };
    if now >= start.deadline_ms {
        return Err(Error::Timeout.into());
    }
    authority.revalidate(&selection, &segment, &access, now)?;
    let anchor = journal.commit_acquire(now, store, &selection, &segment, previous)?;
    *pool = next_pool;
    *book = next_book;
    Ok(Reservation {
        start,
        anchor,
        selection,
        segment,
        access,
        negotiated,
    })
}

/// Owns the child until a checked startup completes. The raw Process
/// cannot be extracted before bootstrap, except to retire it without RPC.
pub struct StartingProcess {
    process: Process,
    reservation: Reservation,
}
pub struct ReadyProcess {
    pub(super) process: Process,
    pub(super) lease: Lease,
    pub(super) session: codex::Session,
    pub(super) generation: u64,
    pub(super) segment: Segment,
}
impl ReadyProcess {
    pub fn worker(&self) -> crate::lifecycle::WorkerId {
        self.process.worker()
    }
    pub fn lease(&self) -> &Lease {
        &self.lease
    }
    pub fn generation(&self) -> u64 {
        self.generation
    }
    pub fn segment(&self) -> &Segment {
        &self.segment
    }
    pub fn into_retirement(self) -> super::retirement::RetiringProcess {
        super::retirement::RetiringProcess::new(self.process)
    }
    #[cfg(any(test, feature = "codex-legacy-lab"))]
    pub fn into_lab_parts(self) -> (Process, Lease, codex::Session) {
        (self.process, self.lease, self.session)
    }
}
impl StartingProcess {
    pub fn worker(&self) -> crate::lifecycle::WorkerId {
        self.process.worker()
    }
    pub fn into_retirement(self) -> super::retirement::RetiringProcess {
        super::retirement::RetiringProcess::new(self.process)
    }

    /// The journal and authority are checked on both sides of each startup
    /// read/write, before the lease becomes Ready. On failure retain this
    /// owner for explicit stop/reap; no retry of a partial initialization.
    pub async fn bootstrap(
        &mut self,
        pool: &mut Pool,
        journal: &Journal,
        store: &mut impl AnchorStore,
        authority: &mut impl Authority,
        review: bootstrap::Review,
        connection: codex::ConnectionId,
        resume: Option<codex::NativeThreadRef>,
        decoder: &mut codex::wire_v2::startup::Decoder,
        host: &mut impl codex::wire_v2::startup::Host,
        observation: Observation,
        timeout_ms: u64,
        clock: impl FnMut() -> u64,
    ) -> Result<(Lease, codex::Session), Failure> {
        let reservation = &self.reservation;
        self.process
            .bootstrap_pinned_checked(
                pool,
                review,
                connection,
                resume,
                &reservation.selection.snapshot,
                &reservation.negotiated,
                decoder,
                host,
                observation,
                timeout_ms,
                clock,
                |now| reservation.check(journal, store, authority, now),
            )
            .await
            .map_err(Failure::from)
    }
    /// Consume the starting owner only after the actual bootstrap lease
    /// and session match its exact physical connection and Pool worker.
    #[cfg(any(test, feature = "codex-legacy-lab"))]
    pub fn ready(
        self,
        pool: &Pool,
        lease: Lease,
        session: codex::Session,
    ) -> Result<ReadyProcess, Failure> {
        match self.ready_owned(pool, lease, session) {
            Ok(ready) => Ok(ready),
            Err((mut starting, error)) => {
                let _ = starting
                    .process
                    .emergency_stop(starting.reservation.start.worker);
                Err(error)
            }
        }
    }

    /// Retain the physical owner on a rejected handoff; callers must stop
    /// and reap it rather than lose the only handle.
    pub fn ready_owned(
        self,
        pool: &Pool,
        lease: Lease,
        session: codex::Session,
    ) -> Result<ReadyProcess, (Self, Failure)> {
        let w = match pool.worker(self.reservation.start.worker) {
            Ok(w) => w,
            Err(e) => return Err((self, Error::from(e).into())),
        };
        if lease.worker != self.reservation.start.worker
            || lease.run != self.reservation.start.run
            || !matches!(&w.state, State::Running(current) if current == &lease)
            || session.thread() != &self.reservation.segment.thread
            || self.process.connection.as_ref() != Some(session.connection())
            || session.phase() != codex::Phase::Ready
            || self.process.closed
            || self.process.interrupted_io
        {
            return Err((self, Error::State.into()));
        }
        Ok(ReadyProcess {
            process: self.process,
            lease,
            session,
            generation: self.reservation.selection.generation,
            segment: self.reservation.segment,
        })
    }
}

/// Explicit fence after a failed start. Never release or silently reissue
/// an unused reservation; a physical cleanup review is still required.
pub fn fence_failed_start(
    journal: &mut Journal,
    store: &mut impl AnchorStore,
    now: u64,
    account: &crate::AccountKey,
    generation: u64,
    run: &ai_domain::RunId,
    evidence: &EvidenceId,
) -> Result<Anchor, Failure> {
    let previous = journal.require_published(store)?;
    journal.fence_run(now, account, generation, run, evidence)?;
    let next = journal.anchor()?;
    crate::codex::profile_journal::publish_anchor(store, previous, next)?;
    Ok(next)
}
