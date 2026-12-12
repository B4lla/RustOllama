//! D198/D199 experimental prefill/decode handoff. No tensor serializer,
//! physical allocations or automatic live migration. Host authenticates every
//! receipt and owns both reservations until confirmed physical cleanup.
use super::{Error, Session, present};
use crate::transport::Digest;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Plan {
    pub source: Session,
    pub target: Session,
    pub source_reservation: Digest,
    pub target_reservation: Digest,
    pub pool_snapshot: Digest,
    pub format: Digest,
    pub history: Digest,
    pub tokenizer: Digest,
    pub sampling: Digest,
    pub compatibility: Digest,
    pub route: Digest,
    pub review: Digest,
    pub measurement: Digest,
    pub prompt_tokens: u64,
    pub max_bytes: u64,
    /// Host-authenticated comparable transfer vs reconstruction measurement.
    pub transfer_micros: u64,
    pub rebuild_micros: u64,
    pub observed_at: u64,
    pub deadline: u64,
    pub opt_in: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Prefilled {
    pub plan: Plan,
    pub manifest: Digest,
    pub tokens: u64,
    pub bytes: u64,
    pub receipt: Digest,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Imported {
    pub source: Prefilled,
    pub target_manifest: Digest,
    pub history: Digest,
    pub tokens: u64,
    pub bytes: u64,
    pub consistency: Digest,
    pub receipt: Digest,
    pub elapsed_micros: u64,
}

/// Cleanup must establish physical absence, including partial imports,
/// in-flight transfer buffers and reservations on the corresponding node.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cleanup {
    pub plan: Plan,
    pub source_absent: bool,
    pub target_absent: bool,
    pub receipt: Digest,
}

pub trait Authority {
    /// Verify exact model/layout/sampling compatibility, measured gain,
    /// owner review, and both pre-existing physical reservations.
    fn admit(&mut self, plan: Plan) -> bool;
    fn prefilled(&mut self, receipt: Prefilled) -> bool;
    /// Verify actual content and equivalence, not self-reported remote flags.
    fn imported(&mut self, receipt: Imported) -> bool;
    fn cleaned(&mut self, receipt: Cleanup) -> bool;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Reserved,
    Prefilling,
    Transferring,
    ReleasingSource,
    Ready,
    Unknown,
    Released,
    HandedOff,
}

/// Non-clone permit for the same target generation and reservation. The
/// durable supervisor still owns dispatch and must recheck the global lease.
#[derive(Debug)]
pub struct DecodePermit {
    plan: Plan,
    imported: Imported,
}
impl DecodePermit {
    pub fn session(&self) -> Session {
        self.plan.target
    }
    pub fn reservation(&self) -> Digest {
        self.plan.target_reservation
    }
    pub fn history(&self) -> Digest {
        self.plan.history
    }
    pub fn manifest(&self) -> Digest {
        self.imported.target_manifest
    }
    pub fn deadline(&self) -> u64 {
        self.plan.deadline
    }
}

pub struct Handoff {
    plan: Plan,
    state: State,
    last_clock: u64,
    prefilled: Option<Prefilled>,
    imported: Option<Imported>,
    source_cleanup: Option<Digest>,
}

impl Handoff {
    pub fn new(
        plan: Plan,
        now: u64,
        max_age: u64,
        authority: &mut impl Authority,
    ) -> Result<Self, Error> {
        if !plan.source.valid()
            || !plan.target.valid()
            || plan.source.scope != plan.target.scope
            || plan.source.session != plan.target.session
            || plan.source.model != plan.target.model
            || plan.target.generation <= plan.source.generation
            || plan.source.placement == plan.target.placement
            || plan.prompt_tokens == 0
            || plan.max_bytes == 0
            || plan.transfer_micros == 0
            || plan.rebuild_micros == 0
            || max_age == 0
            || plan.deadline <= now
        {
            return Err(Error::Invalid);
        }
        let evidence = [
            plan.source_reservation,
            plan.target_reservation,
            plan.pool_snapshot,
            plan.compatibility,
            plan.route,
            plan.review,
            plan.measurement,
        ];
        for (i, d) in evidence.iter().enumerate() {
            if !present(*d) || evidence[..i].contains(d) {
                return Err(Error::MissingEvidence);
            }
        }
        if ![plan.format, plan.history, plan.tokenizer, plan.sampling]
            .into_iter()
            .all(present)
        {
            return Err(Error::Invalid);
        }
        if !plan.opt_in || plan.transfer_micros >= plan.rebuild_micros {
            return Err(Error::Unsupported);
        }
        let fresh_until = plan
            .observed_at
            .checked_add(max_age)
            .ok_or(Error::Overflow)?;
        if plan.observed_at > now || now >= fresh_until || plan.deadline > fresh_until {
            return Err(Error::WrongState);
        }
        if !authority.admit(plan) {
            return Err(Error::Unconfirmed);
        }
        Ok(Self {
            plan,
            state: State::Reserved,
            last_clock: now,
            prefilled: None,
            imported: None,
            source_cleanup: None,
        })
    }

    pub fn state(&self) -> State {
        self.state
    }

    /// The host can stop both leases even if no transfer callback arrives.
    /// A timeout is not physical cleanup and cannot authorize reconstruction.
    pub fn expire(&mut self, now: u64) -> Option<Plan> {
        if matches!(
            self.state,
            State::Reserved
                | State::Prefilling
                | State::Transferring
                | State::ReleasingSource
                | State::Ready
        ) && !self.timely(now)
        {
            self.state = State::Unknown;
            return Some(self.plan);
        }
        None
    }

    /// Exact outstanding cleanup scope, including a partial source release.
    /// HandedOff transfers ownership to the durable target supervisor.
    pub fn pending_cleanup(&self) -> Option<(Plan, bool)> {
        (self.state == State::Unknown).then_some((self.plan, self.source_cleanup.is_some()))
    }

    fn timely(&self, now: u64) -> bool {
        now >= self.last_clock && now < self.plan.deadline
    }

    fn fresh_receipt(&self, digest: Digest) -> bool {
        present(digest)
            && ![
                self.plan.source_reservation,
                self.plan.target_reservation,
                self.plan.pool_snapshot,
                self.plan.compatibility,
                self.plan.route,
                self.plan.review,
                self.plan.measurement,
            ]
            .contains(&digest)
            && self.prefilled.is_none_or(|p| p.receipt != digest)
            && self
                .imported
                .is_none_or(|p| p.receipt != digest && p.consistency != digest)
            && self.source_cleanup != Some(digest)
    }

    /// One prefill intent, never replay after ambiguous physical effects.
    pub fn begin(&mut self, now: u64, authority: &mut impl Authority) -> Result<Plan, Error> {
        if self.state != State::Reserved {
            return Err(Error::WrongState);
        }
        if !self.timely(now) || !authority.admit(self.plan) {
            self.state = State::Unknown;
            return Err(Error::Unconfirmed);
        }
        self.state = State::Prefilling;
        self.last_clock = now;
        Ok(self.plan)
    }

    /// Returns the exact bounded export descriptor for one transfer.
    pub fn prefilled(
        &mut self,
        receipt: Prefilled,
        now: u64,
        authority: &mut impl Authority,
    ) -> Result<Prefilled, Error> {
        if self.state != State::Prefilling {
            return Err(Error::WrongState);
        }
        if !self.timely(now)
            || receipt.plan != self.plan
            || !present(receipt.manifest)
            || receipt.tokens != self.plan.prompt_tokens
            || receipt.bytes == 0
            || receipt.bytes > self.plan.max_bytes
            || !self.fresh_receipt(receipt.receipt)
            || !authority.prefilled(receipt)
        {
            self.state = State::Unknown;
            return Err(Error::Unconfirmed);
        }
        self.prefilled = Some(receipt);
        self.last_clock = now;
        self.state = State::Transferring;
        Ok(receipt)
    }

    /// Target must prove an exact import and consistency. A slower actual
    /// transfer is also rejected, not silently switched to reconstruction.
    pub fn imported(
        &mut self,
        receipt: Imported,
        now: u64,
        authority: &mut impl Authority,
    ) -> Result<(), Error> {
        if self.state != State::Transferring {
            return Err(Error::WrongState);
        }
        if !self.timely(now)
            || self.prefilled != Some(receipt.source)
            || !present(receipt.target_manifest)
            || receipt.history != self.plan.history
            || receipt.tokens != self.plan.prompt_tokens
            || receipt.bytes == 0
            || receipt.bytes > self.plan.max_bytes
            || receipt.elapsed_micros == 0
            || receipt.elapsed_micros >= self.plan.rebuild_micros
            || !self.fresh_receipt(receipt.receipt)
            || !self.fresh_receipt(receipt.consistency)
            || receipt.receipt == receipt.consistency
            || !authority.imported(receipt)
        {
            self.state = State::Unknown;
            return Err(Error::Unconfirmed);
        }
        self.imported = Some(receipt);
        self.last_clock = now;
        self.state = State::ReleasingSource;
        Ok(())
    }

    pub fn source_released(
        &mut self,
        receipt: Cleanup,
        now: u64,
        authority: &mut impl Authority,
    ) -> Result<(), Error> {
        if self.state != State::ReleasingSource {
            return Err(Error::WrongState);
        }
        if !self.timely(now)
            || receipt.plan != self.plan
            || !receipt.source_absent
            || receipt.target_absent
            || !self.fresh_receipt(receipt.receipt)
            || !authority.cleaned(receipt)
        {
            self.state = State::Unknown;
            return Err(Error::Unconfirmed);
        }
        self.source_cleanup = Some(receipt.receipt);
        self.last_clock = now;
        self.state = State::Ready;
        Ok(())
    }

    /// At most one permit; no decode before source release and target proof.
    pub fn decode(
        &mut self,
        now: u64,
        authority: &mut impl Authority,
    ) -> Result<DecodePermit, Error> {
        if self.state != State::Ready {
            return Err(Error::WrongState);
        }
        if !self.timely(now) {
            self.state = State::Unknown;
            return Err(Error::Unconfirmed);
        }
        let imported = self.imported.ok_or(Error::Unknown)?;
        // Reauthenticate the target after source cleanup; admit() originally
        // required both reservations and is intentionally not called here.
        if !authority.imported(imported) {
            self.state = State::Unknown;
            return Err(Error::Unconfirmed);
        }
        self.state = State::HandedOff;
        Ok(DecodePermit {
            plan: self.plan,
            imported,
        })
    }

    pub fn stop(&mut self) -> Result<(), Error> {
        if matches!(self.state, State::Released | State::HandedOff) {
            return Err(Error::WrongState);
        }
        self.state = State::Unknown;
        Ok(())
    }

    /// Physical cleanup may arrive after expiry; both reservations must be
    /// reconciled. A cancelled handoff cannot issue a decode permit or retry.
    pub fn cleanup(
        &mut self,
        receipt: Cleanup,
        authority: &mut impl Authority,
    ) -> Result<(), Error> {
        if self.state != State::Unknown {
            return Err(Error::WrongState);
        }
        if receipt.plan != self.plan
            || !receipt.source_absent
            || !receipt.target_absent
            || !self.fresh_receipt(receipt.receipt)
            || !authority.cleaned(receipt)
        {
            return Err(Error::Unconfirmed);
        }
        self.state = State::Released;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn d(n: u8) -> Digest {
        [n; 32]
    }
    fn plan() -> Plan {
        let source = Session {
            scope: d(1),
            session: d(2),
            model: d(3),
            runtime: d(4),
            placement: d(5),
            generation: 1,
        };
        let target = Session {
            runtime: d(6),
            placement: d(7),
            generation: 2,
            ..source
        };
        Plan {
            source,
            target,
            source_reservation: d(8),
            target_reservation: d(9),
            pool_snapshot: d(10),
            format: d(11),
            history: d(12),
            tokenizer: d(13),
            sampling: d(14),
            compatibility: d(15),
            route: d(16),
            review: d(17),
            measurement: d(18),
            prompt_tokens: 32,
            max_bytes: 4096,
            transfer_micros: 10,
            rebuild_micros: 30,
            observed_at: 90,
            deadline: 120,
            opt_in: true,
        }
    }
    struct Auth(bool);
    impl Authority for Auth {
        fn admit(&mut self, _: Plan) -> bool {
            self.0
        }
        fn prefilled(&mut self, _: Prefilled) -> bool {
            self.0
        }
        fn imported(&mut self, _: Imported) -> bool {
            self.0
        }
        fn cleaned(&mut self, _: Cleanup) -> bool {
            self.0
        }
    }
    fn export(p: Plan) -> Prefilled {
        Prefilled {
            plan: p,
            manifest: d(19),
            tokens: p.prompt_tokens,
            bytes: 2048,
            receipt: d(20),
        }
    }
    fn import(p: Prefilled) -> Imported {
        Imported {
            source: p,
            target_manifest: d(21),
            history: p.plan.history,
            tokens: p.tokens,
            bytes: p.bytes,
            consistency: d(22),
            receipt: d(23),
            elapsed_micros: 15,
        }
    }
    fn release(p: Plan, both: bool) -> Cleanup {
        Cleanup {
            plan: p,
            source_absent: true,
            target_absent: both,
            receipt: d(24),
        }
    }
    #[test]
    fn exact_handoff_requires_source_cleanup_before_one_decode_permit() -> Result<(), Error> {
        let p = plan();
        let mut h = Handoff::new(p, 100, 40, &mut Auth(true))?;
        h.begin(101, &mut Auth(true))?;
        let e = h.prefilled(export(p), 102, &mut Auth(true))?;
        h.imported(import(e), 103, &mut Auth(true))?;
        assert!(matches!(
            h.decode(104, &mut Auth(true)),
            Err(Error::WrongState)
        ));
        h.source_released(release(p, false), 104, &mut Auth(true))?;
        let permit = h.decode(105, &mut Auth(true))?;
        assert_eq!(permit.session(), p.target);
        assert_eq!(permit.reservation(), p.target_reservation);
        assert!(matches!(
            h.decode(106, &mut Auth(true)),
            Err(Error::WrongState)
        ));
        Ok(())
    }
    #[test]
    fn expiry_without_callback_fences_both_reservations() -> Result<(), Error> {
        let p = plan();
        let mut h = Handoff::new(p, 100, 40, &mut Auth(true))?;
        h.begin(101, &mut Auth(true))?;
        assert_eq!(h.expire(120), Some(p));
        assert_eq!(h.expire(121), None);
        assert_eq!(h.pending_cleanup(), Some((p, false)));
        assert!(matches!(
            h.decode(121, &mut Auth(true)),
            Err(Error::WrongState)
        ));
        assert_eq!(
            h.cleanup(release(p, false), &mut Auth(true)),
            Err(Error::Unconfirmed)
        );
        h.cleanup(release(p, true), &mut Auth(true))?;
        assert_eq!(h.pending_cleanup(), None);
        Ok(())
    }

    #[test]
    fn expiry_after_source_cleanup_retains_target_obligation() -> Result<(), Error> {
        let p = plan();
        let mut h = Handoff::new(p, 100, 40, &mut Auth(true))?;
        h.begin(101, &mut Auth(true))?;
        let e = h.prefilled(export(p), 102, &mut Auth(true))?;
        h.imported(import(e), 103, &mut Auth(true))?;
        h.source_released(release(p, false), 104, &mut Auth(true))?;
        assert_eq!(h.expire(120), Some(p));
        assert_eq!(h.pending_cleanup(), Some((p, true)));
        assert!(matches!(
            h.decode(120, &mut Auth(true)),
            Err(Error::WrongState)
        ));
        let mut c = release(p, true);
        c.receipt = d(25);
        h.cleanup(c, &mut Auth(true))?;
        assert_eq!(h.state(), State::Released);
        Ok(())
    }
    #[test]
    fn rejects_cross_scope_alias_and_no_gain() {
        let mut p = plan();
        p.target.scope = d(99);
        assert!(matches!(
            Handoff::new(p, 100, 40, &mut Auth(true)),
            Err(Error::Invalid)
        ));
        p = plan();
        p.target_reservation = p.source_reservation;
        assert!(matches!(
            Handoff::new(p, 100, 40, &mut Auth(true)),
            Err(Error::MissingEvidence)
        ));
        p = plan();
        p.transfer_micros = p.rebuild_micros;
        assert!(matches!(
            Handoff::new(p, 100, 40, &mut Auth(true)),
            Err(Error::Unsupported)
        ));
    }
    #[test]
    fn invalid_import_fences_both_reservations_until_cleanup() -> Result<(), Error> {
        let p = plan();
        let mut h = Handoff::new(p, 100, 40, &mut Auth(true))?;
        h.begin(101, &mut Auth(true))?;
        let e = h.prefilled(export(p), 102, &mut Auth(true))?;
        let mut i = import(e);
        i.history = d(99);
        assert_eq!(h.imported(i, 103, &mut Auth(true)), Err(Error::Unconfirmed));
        assert_eq!(h.state(), State::Unknown);
        assert_eq!(
            h.cleanup(release(p, false), &mut Auth(true)),
            Err(Error::Unconfirmed)
        );
        assert_eq!(
            h.cleanup(release(p, true), &mut Auth(false)),
            Err(Error::Unconfirmed)
        );
        h.cleanup(release(p, true), &mut Auth(true))?;
        assert_eq!(h.state(), State::Released);
        Ok(())
    }
    #[test]
    fn expired_or_slow_transfer_cannot_decode() -> Result<(), Error> {
        let p = plan();
        let mut h = Handoff::new(p, 100, 40, &mut Auth(true))?;
        h.begin(101, &mut Auth(true))?;
        let e = h.prefilled(export(p), 102, &mut Auth(true))?;
        let mut i = import(e);
        i.elapsed_micros = p.rebuild_micros;
        assert_eq!(h.imported(i, 103, &mut Auth(true)), Err(Error::Unconfirmed));
        assert_eq!(h.state(), State::Unknown);
        let mut h = Handoff::new(p, 100, 40, &mut Auth(true))?;
        h.begin(101, &mut Auth(true))?;
        assert_eq!(
            h.prefilled(export(p), 120, &mut Auth(true)),
            Err(Error::Unconfirmed)
        );
        Ok(())
    }
    #[test]
    fn stale_review_and_revoked_target_fail_closed() -> Result<(), Error> {
        let p = plan();
        assert!(matches!(
            Handoff::new(p, 100, 20, &mut Auth(true)),
            Err(Error::WrongState)
        ));
        let mut h = Handoff::new(p, 100, 40, &mut Auth(true))?;
        h.begin(101, &mut Auth(true))?;
        let e = h.prefilled(export(p), 102, &mut Auth(true))?;
        h.imported(import(e), 103, &mut Auth(true))?;
        h.source_released(release(p, false), 104, &mut Auth(true))?;
        assert!(matches!(
            h.decode(105, &mut Auth(false)),
            Err(Error::Unconfirmed)
        ));
        let mut c = release(p, true);
        c.receipt = d(25);
        h.cleanup(c, &mut Auth(true))?;
        Ok(())
    }
}
