//! Offline ranking of already reviewed routes for a new session.
//! Not a NIC collector, authorization authority, or live failover mechanism.
use crate::distributed::{Cleanup, Digest};
use std::net::IpAddr;

const MAX_ROUTES: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    InvalidPolicy,
    InvalidInventory,
    NoEligibleRoute,
    ManualUnavailable,
    CleanupUnconfirmed,
    ReviewChanged,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Profile {
    Lan,
    Direct,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Candidate {
    pub id: u64,
    pub interface: u64,
    pub peer: Digest,
    pub source: IpAddr,
    pub destination: IpAddr,
    pub profile: Profile,
    pub review: Digest,
    pub measurement: Digest,
    pub observed_at: u64,
    pub expires_at: u64,
    pub outbound_bps: u64,
    pub inbound_bps: u64,
    pub rtt_micros: u64,
    pub link_up: bool,
    pub revoked: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Policy {
    pub peer: Digest,
    pub now: u64,
    pub max_age: u64,
    pub min_bps: u64,
    pub max_rtt_micros: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    Manual(u64),
    Automatic,
    // The host must authenticate the cleanup receipt separately.
    NewSessionLan {
        previous: u64,
        cleanup: Cleanup,
    },
}

fn valid_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => ip.is_private(),
        IpAddr::V6(ip) => ip.is_unique_local(),
    }
}

impl Candidate {
    fn valid(&self) -> bool {
        self.id != 0
            && self.interface != 0
            && self.peer != [0; 32]
            && self.review != [0; 32]
            && valid_ip(self.source)
            && valid_ip(self.destination)
            && self.source != self.destination
            && self.source.is_ipv4() == self.destination.is_ipv4()
            && self.observed_at < self.expires_at
    }

    fn bottleneck(&self) -> u64 {
        self.outbound_bps.min(self.inbound_bps)
    }

    fn eligible(&self, policy: Policy) -> bool {
        self.peer == policy.peer
            && self.link_up
            && !self.revoked
            && self.measurement != [0; 32]
            && self.observed_at <= policy.now
            && policy.now - self.observed_at <= policy.max_age
            && policy.now < self.expires_at
            && self.bottleneck() >= policy.min_bps
            && self.rtt_micros != 0
            && self.rtt_micros <= policy.max_rtt_micros
    }
}

fn validate(routes: &[Candidate], policy: Policy) -> Result<(), Error> {
    if policy.peer == [0; 32]
        || policy.max_age == 0
        || policy.min_bps == 0
        || policy.max_rtt_micros == 0
    {
        return Err(Error::InvalidPolicy);
    }
    if routes.len() > MAX_ROUTES {
        return Err(Error::InvalidInventory);
    }
    for (index, route) in routes.iter().enumerate() {
        if !route.valid()
            || routes[..index].iter().any(|other| other.id == route.id)
        {
            return Err(Error::InvalidInventory);
        }
    }
    Ok(())
}

/// Rank only eligible, reviewed candidates. Automatic ranking is not an
/// optimization acceptance gate (D190), and does not start a connection.
pub fn select(
    routes: &[Candidate],
    policy: Policy,
    choice: Choice,
) -> Result<Candidate, Error> {
    validate(routes, policy)?;
    if let Choice::Manual(id) = choice {
        return routes
            .iter()
            .find(|route| route.id == id && route.eligible(policy))
            .copied()
            .ok_or(Error::ManualUnavailable);
    }
    if let Choice::NewSessionLan { cleanup, .. } = choice {
        if cleanup != Cleanup::ConfirmedByHost {
            return Err(Error::CleanupUnconfirmed);
        }
    }
    routes
        .iter()
        .filter(|route| {
            route.eligible(policy)
                && match choice {
                    Choice::NewSessionLan { previous, .. } => {
                        previous != 0 && route.id != previous && route.profile == Profile::Lan
                    }
                    _ => true,
                }
        })
        .min_by(|a, b| {
            b.bottleneck()
                .cmp(&a.bottleneck())
                .then_with(|| a.rtt_micros.cmp(&b.rtt_micros))
                .then_with(|| a.id.cmp(&b.id))
        })
        .copied()
        .ok_or(Error::NoEligibleRoute)
}

/// Before admission, compare the full selection against the new reviewed
/// snapshot. Never substitute a different interface, endpoint or review.
pub fn revalidate(
    routes: &[Candidate],
    policy: Policy,
    selected: Candidate,
) -> Result<(), Error> {
    let current = select(routes, policy, Choice::Manual(selected.id))?;
    if current != selected {
        return Err(Error::ReviewChanged);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    fn route(id: u64, profile: Profile, bps: u64) -> Candidate {
        Candidate {
            id,
            interface: id,
            peer: [1; 32],
            source: Ipv4Addr::new(192, 168, 1, 1).into(),
            destination: Ipv4Addr::new(192, 168, 1, 2).into(),
            profile,
            review: [2; 32],
            measurement: [3; 32],
            observed_at: 90,
            expires_at: 120,
            outbound_bps: bps,
            inbound_bps: bps,
            rtt_micros: 100,
            link_up: true,
            revoked: false,
        }
    }

    fn policy() -> Policy {
        Policy {
            peer: [1; 32],
            now: 100,
            max_age: 20,
            min_bps: 100,
            max_rtt_micros: 200,
        }
    }

    #[test]
    fn ranking_uses_measured_bottleneck_not_nominal_profile() {
        let lan = route(1, Profile::Lan, 900);
        let mut direct = route(2, Profile::Direct, 9_000);
        direct.inbound_bps = 800;
        assert_eq!(
            select(&[direct, lan], policy(), Choice::Automatic),
            Ok(lan)
        );
        direct.inbound_bps = 8_000;
        assert_eq!(
            select(&[lan, direct], policy(), Choice::Automatic),
            Ok(direct)
        );
    }

    #[test]
    fn manual_is_exact_and_never_falls_back() {
        let lan = route(1, Profile::Lan, 900);
        let mut direct = route(2, Profile::Direct, 9_000);
        assert_eq!(
            select(&[lan, direct], policy(), Choice::Manual(1)),
            Ok(lan)
        );
        direct.revoked = true;
        assert_eq!(
            select(&[lan, direct], policy(), Choice::Manual(2)),
            Err(Error::ManualUnavailable)
        );
    }

    #[test]
    fn automatic_excludes_unavailable_or_unreviewed_measurements() {
        let lan = route(1, Profile::Lan, 900);
        let direct = route(2, Profile::Direct, 9_000);
        for rejected in [
            Candidate {
                link_up: false,
                ..direct
            },
            Candidate {
                revoked: true,
                ..direct
            },
            Candidate {
                observed_at: 101,
                ..direct
            },
            Candidate {
                observed_at: 79,
                ..direct
            },
            Candidate {
                expires_at: 100,
                ..direct
            },
            Candidate {
                measurement: [0; 32],
                ..direct
            },
            Candidate {
                peer: [4; 32],
                ..direct
            },
            Candidate {
                rtt_micros: 0,
                ..direct
            },
            Candidate {
                rtt_micros: 201,
                ..direct
            },
            Candidate {
                inbound_bps: 99,
                ..direct
            },
        ] {
            assert_eq!(
                select(&[rejected, lan], policy(), Choice::Automatic),
                Ok(lan)
            );
        }
    }

    #[test]
    fn duplicates_and_invalid_endpoints_fail_closed() {
        let lan = route(1, Profile::Lan, 900);
        assert_eq!(
            select(&[lan, lan], policy(), Choice::Automatic),
            Err(Error::InvalidInventory)
        );
        for invalid in [
            Candidate {
                source: Ipv4Addr::LOCALHOST.into(),
                ..lan
            },
            Candidate {
                destination: lan.source,
                ..lan
            },
            Candidate {
                interface: 0,
                ..lan
            },
            Candidate {
                review: [0; 32],
                ..lan
            },
        ] {
            assert_eq!(
                select(&[invalid], policy(), Choice::Automatic),
                Err(Error::InvalidInventory)
            );
        }
    }

    #[test]
    fn ties_are_stable_across_inventory_order() {
        let a = route(1, Profile::Lan, 900);
        let b = route(2, Profile::Direct, 900);
        assert_eq!(select(&[a, b], policy(), Choice::Automatic), Ok(a));
        assert_eq!(select(&[b, a], policy(), Choice::Automatic), Ok(a));
        let b = Candidate {
            rtt_micros: 99,
            ..b
        };
        assert_eq!(select(&[a, b], policy(), Choice::Automatic), Ok(b));
    }

    #[test]
    fn fallback_requires_confirmed_cleanup_and_an_alternative_lan() {
        let lan = route(1, Profile::Lan, 900);
        let direct = route(2, Profile::Direct, 9_000);
        let other_direct = route(3, Profile::Direct, 8_000);
        let routes = [lan, direct, other_direct];
        assert_eq!(
            select(
                &routes,
                policy(),
                Choice::NewSessionLan {
                    previous: 2,
                    cleanup: Cleanup::Unconfirmed,
                }
            ),
            Err(Error::CleanupUnconfirmed)
        );
        assert_eq!(
            select(
                &routes,
                policy(),
                Choice::NewSessionLan {
                    previous: 2,
                    cleanup: Cleanup::ConfirmedByHost,
                }
            ),
            Ok(lan)
        );
        assert_eq!(
            select(
                &[direct, other_direct],
                policy(),
                Choice::NewSessionLan {
                    previous: 2,
                    cleanup: Cleanup::ConfirmedByHost,
                }
            ),
            Err(Error::NoEligibleRoute)
        );
    }

    #[test]
    fn revalidation_rejects_changed_review_or_interface() {
        let lan = route(1, Profile::Lan, 900);
        assert_eq!(revalidate(&[lan], policy(), lan), Ok(()));
        for changed in [
            Candidate {
                interface: 2,
                ..lan
            },
            Candidate {
                review: [4; 32],
                ..lan
            },
        ] {
            assert_eq!(
                revalidate(&[changed], policy(), lan),
                Err(Error::ReviewChanged)
            );
        }
        let later = Policy {
            now: 120,
            ..policy()
        };
        assert_eq!(
            revalidate(&[lan], later, lan),
            Err(Error::ManualUnavailable)
        );
    }

    #[test]
    fn policy_and_inventory_bounds() {
        let lan = route(1, Profile::Lan, 900);
        assert_eq!(
            select(&[], policy(), Choice::Automatic),
            Err(Error::NoEligibleRoute)
        );
        assert_eq!(
            select(&[lan; MAX_ROUTES + 1], policy(), Choice::Automatic),
            Err(Error::InvalidInventory)
        );
        let invalid = Policy {
            min_bps: 0,
            ..policy()
        };
        assert_eq!(
            select(&[lan], invalid, Choice::Automatic),
            Err(Error::InvalidPolicy)
        );
    }
}
