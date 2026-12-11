//! D200: explicit draft selection against authenticated, exact capability evidence.
//! This is an experimental planning gate, not a model loader or product activation.
use super::{Error, MAX_DRAFT_TOKENS, present, spec_execution::Cycle, speculative::Configuration};
use crate::transport::Digest;

pub const MAX_CANDIDATES: usize = 512;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Candidate {
    pub config: Configuration,
    /// Independent upstream compatibility and effective-device observation.
    pub upstream: Digest,
    pub effective_device: Digest,
    pub device_receipt: Digest,
    pub observed_at: u64,
    pub expires_at: u64,
    pub weights_bytes: u64,
    pub working_bytes: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Choice {
    pub config: Configuration,
    /// Exact review of the selected model/runtime/device, not a global flag.
    pub review: Digest,
    pub reservation: Digest,
    pub pool_snapshot: Digest,
    pub budget_bytes: u64,
    pub expires_at: u64,
}

/// Host must authenticate compatibility, effective device, review and the
/// dedicated reservation. Advertised accelerator presence is not evidence.
pub trait Authority {
    fn verify(&mut self, choice: Choice, candidate: Candidate) -> bool;
}

/// Non-clone planning result. Consuming it creates only a local state machine.
#[derive(Debug)]
pub struct Selection {
    candidate: Candidate,
    choice: Choice,
    selected_at: u64,
    valid_until: u64,
}

impl Selection {
    pub fn configuration(&self) -> Configuration {
        self.candidate.config
    }

    pub fn required_bytes(&self) -> u64 {
        // Checked by select; fields are private and immutable.
        self.candidate.weights_bytes + self.candidate.working_bytes
    }

    /// The caller still owns the physical F21 lease and must recheck it at
    /// dispatch. This prevents a stale selection from starting a local cycle.
    pub fn into_cycle(
        self,
        history: Digest,
        output_limit: u64,
        now: u64,
        deadline: u64,
        authority: &mut impl Authority,
    ) -> Result<Cycle, Error> {
        if now < self.selected_at || now >= self.valid_until || deadline > self.valid_until {
            return Err(Error::WrongState);
        }
        if !authority.verify(self.choice, self.candidate) {
            return Err(Error::Unconfirmed);
        }
        Cycle::new(
            self.candidate.config,
            history,
            self.choice.reservation,
            output_limit,
            now,
            deadline,
        )
    }
}

/// No automatic ranking, fallback model, or speculative activation.
/// A different driver, tokenizer, sampling mode or placement requires a new
/// authenticated choice and capability record from the host.
pub fn select(
    candidates: &[Candidate],
    choice: Choice,
    now: u64,
    max_age: u64,
    authority: &mut impl Authority,
) -> Result<Selection, Error> {
    let c = choice.config;
    if candidates.is_empty()
        || candidates.len() > MAX_CANDIDATES
        || !c.session.valid()
        || ![
            c.draft_model,
            c.draft_runtime,
            c.draft_device,
            c.target_device,
            c.tokenizer,
            c.sampling,
            c.compatibility_receipt,
            choice.review,
            choice.reservation,
            choice.pool_snapshot,
        ]
        .into_iter()
        .all(present)
        || !(1..=MAX_DRAFT_TOKENS).contains(&c.max_proposal)
        || choice.budget_bytes == 0
        || max_age == 0
        || choice.expires_at <= now
    {
        return Err(Error::Invalid);
    }
    if !c.opt_in {
        return Err(Error::Unsupported);
    }

    let mut matching = candidates.iter().filter(|entry| entry.config == c);
    let candidate = *matching.next().ok_or(Error::Unsupported)?;
    if matching.next().is_some() {
        return Err(Error::Duplicate);
    }
    if candidate.effective_device != c.draft_device {
        return Err(Error::Drift);
    }
    let evidence = [
        c.compatibility_receipt,
        candidate.upstream,
        candidate.device_receipt,
        choice.review,
        choice.reservation,
        choice.pool_snapshot,
    ];
    for (index, digest) in evidence.iter().enumerate() {
        if !present(*digest) || evidence[..index].contains(digest) {
            return Err(Error::MissingEvidence);
        }
    }
    let fresh_until = candidate
        .observed_at
        .checked_add(max_age)
        .ok_or(Error::Overflow)?;
    let valid_until = fresh_until.min(candidate.expires_at).min(choice.expires_at);
    if candidate.observed_at > now || now >= valid_until {
        return Err(Error::WrongState);
    }
    let required = candidate
        .weights_bytes
        .checked_add(candidate.working_bytes)
        .ok_or(Error::Overflow)?;
    if candidate.weights_bytes == 0 || candidate.working_bytes == 0 {
        return Err(Error::Invalid);
    }
    if required > choice.budget_bytes {
        return Err(Error::Budget);
    }
    if !authority.verify(choice, candidate) {
        return Err(Error::Unconfirmed);
    }
    Ok(Selection {
        candidate,
        choice,
        selected_at: now,
        valid_until,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::experiments::strategy_state::Session;

    fn d(n: u8) -> Digest {
        [n; 32]
    }

    fn fixture() -> (Candidate, Choice) {
        let config = Configuration {
            session: Session {
                scope: d(1),
                session: d(2),
                model: d(3),
                runtime: d(4),
                placement: d(5),
                generation: 1,
            },
            draft_model: d(6),
            draft_runtime: d(7),
            draft_device: d(8),
            target_device: d(9),
            tokenizer: d(10),
            sampling: d(11),
            compatibility_receipt: d(12),
            max_proposal: 4,
            opt_in: true,
        };
        (
            Candidate {
                config,
                upstream: d(13),
                effective_device: d(8),
                device_receipt: d(14),
                observed_at: 90,
                expires_at: 130,
                weights_bytes: 100,
                working_bytes: 20,
            },
            Choice {
                config,
                review: d(15),
                reservation: d(16),
                pool_snapshot: d(17),
                budget_bytes: 120,
                expires_at: 120,
            },
        )
    }

    struct Auth(bool);
    impl Authority for Auth {
        fn verify(&mut self, _: Choice, _: Candidate) -> bool {
            self.0
        }
    }

    #[test]
    fn exact_choice_creates_bounded_cycle() -> Result<(), Error> {
        let (candidate, choice) = fixture();
        let selection = select(&[candidate], choice, 100, 25, &mut Auth(true))?;
        assert_eq!(selection.configuration(), choice.config);
        assert_eq!(selection.required_bytes(), 120);
        let mut cycle = selection.into_cycle(d(18), 4, 101, 114, &mut Auth(true))?;
        assert_eq!(cycle.begin(102)?.reservation, choice.reservation);
        Ok(())
    }

    #[test]
    fn never_falls_back_to_another_model_or_sampling() {
        let (candidate, mut choice) = fixture();
        choice.config.draft_model = d(99);
        assert!(matches!(
            select(&[candidate], choice, 100, 25, &mut Auth(true)),
            Err(Error::Unsupported)
        ));
        choice.config = candidate.config;
        choice.config.sampling = d(99);
        assert!(matches!(
            select(&[candidate], choice, 100, 25, &mut Auth(true)),
            Err(Error::Unsupported)
        ));
    }

    #[test]
    fn rejects_advertised_device_without_effective_evidence() {
        let (mut candidate, choice) = fixture();
        candidate.effective_device = d(99);
        assert!(matches!(
            select(&[candidate], choice, 100, 25, &mut Auth(true)),
            Err(Error::Drift)
        ));
        candidate.effective_device = choice.config.draft_device;
        candidate.device_receipt = d(0);
        assert!(matches!(
            select(&[candidate], choice, 100, 25, &mut Auth(true)),
            Err(Error::MissingEvidence)
        ));
    }

    #[test]
    fn rejects_over_budget_duplicate_and_unverified_choices() {
        let (candidate, mut choice) = fixture();
        choice.budget_bytes = 119;
        assert!(matches!(
            select(&[candidate], choice, 100, 25, &mut Auth(true)),
            Err(Error::Budget)
        ));
        choice.budget_bytes = 120;
        assert!(matches!(
            select(&[candidate, candidate], choice, 100, 25, &mut Auth(true)),
            Err(Error::Duplicate)
        ));
        assert!(matches!(
            select(&[candidate], choice, 100, 25, &mut Auth(false)),
            Err(Error::Unconfirmed)
        ));
    }

    #[test]
    fn stale_or_revoked_selection_cannot_start_cycle() -> Result<(), Error> {
        let (candidate, choice) = fixture();
        assert!(matches!(
            select(&[candidate], choice, 115, 25, &mut Auth(true)),
            Err(Error::WrongState)
        ));
        let selected = select(&[candidate], choice, 100, 25, &mut Auth(true))?;
        assert!(matches!(
            selected.into_cycle(d(18), 4, 102, 116, &mut Auth(true)),
            Err(Error::WrongState)
        ));
        let selected = select(&[candidate], choice, 100, 25, &mut Auth(true))?;
        assert!(matches!(
            selected.into_cycle(d(18), 4, 102, 110, &mut Auth(false)),
            Err(Error::Unconfirmed)
        ));
        Ok(())
    }
}
