use ai_performance::experiments::strategy_state::{Error, Session, kv, speculative as spec, moe};
use ai_performance::transport::Digest;

fn d(n: u8) -> Digest { [n; 32] }
fn session() -> Session {
    Session { scope: d(1), session: d(2), model: d(3), runtime: d(4),
        placement: d(5), generation: 1 }
}
fn layout() -> kv::Layout {
    kv::Layout { session: session(), format: d(6), upstream_support: d(7),
        history: d(8), page_bytes: 64, max_pages: 2, max_bytes: 128, paging_opt_in: true }
}
fn page(index: u32) -> kv::Page {
    kv::Page { index, content: d(9), allocated_bytes: 64 }
}

#[test]
fn kv_isolates_sessions_formats_and_generations() -> Result<(), Error> {
    let l = layout();
    let mut lease = kv::Lease::new(l)?;
    lease.record(l.session, l.format, page(0))?;
    let mut alien = l.session;
    alien.scope = d(11);
    assert_eq!(lease.lookup(alien, l.format, 0), Err(Error::Drift));
    alien = l.session; alien.generation += 1;
    assert_eq!(lease.lookup(alien, l.format, 0), Err(Error::Drift));
    assert_eq!(lease.lookup(l.session, d(12), 0), Err(Error::Drift));
    assert_eq!(lease.lookup(l.session, l.format, 0)?, Some(page(0)));
    Ok(())
}
#[test]
fn kv_budget_and_exact_eviction() -> Result<(), Error> {
    let l = layout(); let mut lease = kv::Lease::new(l)?;
    lease.record(l.session, l.format, page(0))?;
    assert_eq!(lease.record(l.session, l.format, page(0)), Err(Error::Duplicate));
    lease.record(l.session, l.format, page(1))?;
    assert_eq!(lease.record(l.session, l.format, page(2)), Err(Error::Budget));
    assert_eq!(lease.evict(l.session, l.format, page(0), d(0)), Err(Error::Unconfirmed));
    assert_eq!(lease.used_bytes(), 128);
    lease.evict(l.session, l.format, page(0), d(13))?;
    lease.record(l.session, l.format, page(2))?;
    assert_eq!(lease.page_count(), 2);
    Ok(())
}
#[test]
fn kv_loss_keeps_capacity_and_requires_new_generation() -> Result<(), Error> {
    let l = layout(); let mut lease = kv::Lease::new(l)?;
    lease.record(l.session, l.format, page(0))?;
    lease.lost()?;
    assert_eq!(lease.state(), kv::State::Unknown);
    assert_eq!(lease.used_bytes(), 64);
    assert!(matches!(lease.reconstruct(l, l.history), Err(Error::Busy)));
    assert_eq!(lease.confirm_release(l.session, l.format, d(0)), Err(Error::Unconfirmed));
    lease.confirm_release(l.session, l.format, d(14))?;
    assert_eq!(lease.used_bytes(), 0);
    assert!(matches!(lease.reconstruct(l, l.history), Err(Error::Drift)));
    let mut next = l; next.session.generation += 1; next.session.placement = d(15);
    let restored = lease.reconstruct(next, l.history)?;
    assert_eq!(restored.page_count(), 0);
    Ok(())
}
#[test]
fn kv_opt_in_and_upstream_evidence_are_required() {
    let mut l = layout(); l.paging_opt_in = false;
    assert!(matches!(kv::Lease::new(l), Err(Error::Unsupported)));
    l.paging_opt_in = true; l.upstream_support = d(0);
    assert!(matches!(kv::Lease::new(l), Err(Error::Unsupported)));
}
fn configuration() -> spec::Configuration {
    spec::Configuration { session: session(), draft_model: d(20), draft_runtime: d(21),
        draft_device: d(22), target_device: d(23), tokenizer: d(24), sampling: d(25),
        compatibility_receipt: d(26), max_proposal: 4, opt_in: true }
}
fn proposal() -> spec::Proposal {
    spec::Proposal { session: session(), step: 1, history: d(27), evidence: d(28),
        tokens: vec![10, 11, 12] }
}
fn verification() -> spec::Verification {
    let c = configuration();
    spec::Verification { session: c.session, step: 1, proposal: d(28),
        target_model: c.session.model, target_device: c.target_device, sampling: c.sampling,
        accepted_prefix: 2, target_token: Some(19), receipt: d(29),
        next_history: d(30), coordination_micros: 100 }
}
#[test]
fn speculative_never_releases_unverified_suffix() -> Result<(), Error> {
    let mut c = spec::Coordinator::new(configuration(), d(27))?;
    c.propose(proposal())?;
    assert_eq!(c.counters().committed, 0);
    let v = c.verify(verification())?;
    assert_eq!(v.tokens, vec![10, 11, 19]);
    assert_eq!(c.counters().proposed, 3);
    assert_eq!(c.counters().accepted, 2);
    assert_eq!(c.counters().committed, 3);
    assert_eq!(c.verify(verification()), Err(Error::WrongState));
    assert_eq!(c.propose(proposal()), Err(Error::Drift));
    Ok(())
}
#[test]
fn speculative_rejects_wrong_target_and_sampling() -> Result<(), Error> {
    let mut c = spec::Coordinator::new(configuration(), d(27))?;
    c.propose(proposal())?;
    let mut v = verification(); v.target_device = d(31);
    assert_eq!(c.verify(v), Err(Error::Drift));
    v = verification(); v.sampling = d(31);
    assert_eq!(c.verify(v), Err(Error::Drift));
    assert_eq!(c.counters().committed, 0);
    Ok(())
}
#[test]
fn speculative_requires_correction_and_bounded_prefix() -> Result<(), Error> {
    let mut c = spec::Coordinator::new(configuration(), d(27))?;
    c.propose(proposal())?;
    let mut v = verification(); v.target_token = None;
    assert_eq!(c.verify(v), Err(Error::Invalid));
    v = verification(); v.accepted_prefix = 4;
    assert_eq!(c.verify(v), Err(Error::Invalid));
    v = verification(); v.accepted_prefix = 0;
    assert_eq!(c.verify(v)?.tokens, vec![19]);
    Ok(())
}
#[test]
fn speculative_cancel_is_not_replay() -> Result<(), Error> {
    let mut c = spec::Coordinator::new(configuration(), d(27))?;
    c.propose(proposal())?;
    c.stop()?;
    assert_eq!(c.state(), spec::State::Unknown);
    assert_eq!(c.counters().committed, 0);
    assert_eq!(c.verify(verification()), Err(Error::WrongState));
    assert_eq!(c.propose(proposal()), Err(Error::Busy));
    Ok(())
}
#[test]
fn speculative_requires_opt_in_and_bounded_proposals() -> Result<(), Error> {
    let mut config = configuration(); config.opt_in = false;
    assert!(matches!(spec::Coordinator::new(config, d(27)), Err(Error::Unsupported)));
    config.opt_in = true;
    let mut c = spec::Coordinator::new(config, d(27))?;
    let mut p = proposal(); p.tokens = vec![1; 5];
    assert_eq!(c.propose(p), Err(Error::Invalid));
    Ok(())
}
fn moe_config() -> moe::Configuration {
    moe::Configuration { session: session(), architecture: d(40), router: d(41),
        upstream_support: d(42), actual_placement: d(43), target_1gbe: true, opt_in: true }
}
fn layers() -> [moe::Layer; 1] {
    [moe::Layer { id: 2, experts: 2, top_k: 1 }]
}
fn pools() -> [moe::Pool; 2] {
    [moe::Pool { id: d(44), weight_budget: 100 },
        moe::Pool { id: d(45), weight_budget: 100 }]
}
fn experts() -> [moe::Expert; 2] {
    [moe::Expert { id: moe::ExpertId { layer: 2, expert: 0 }, pool: d(44),
        weights: d(46), bytes: 100, residency: moe::Residency::Resident },
     moe::Expert { id: moe::ExpertId { layer: 2, expert: 1 }, pool: d(45),
        weights: d(47), bytes: 100, residency: moe::Residency::Cached }]
}
fn observations() -> [moe::Observation; 2] {
    let e = experts();
    [moe::Observation { id: e[0].id, pool: e[0].pool, activations: 8,
        wire_weight_bytes: 0, wire_activation_bytes: 32, per_token_remote_weights: false },
     moe::Observation { id: e[1].id, pool: e[1].pool, activations: 2,
        wire_weight_bytes: 100, wire_activation_bytes: 16, per_token_remote_weights: false }]
}
#[test]
fn moe_requires_all_experts_and_pool_budgets() {
    let e = experts();
    assert!(matches!(moe::Plan::new(moe_config(), &layers(), &pools(), &e[..1]),
        Err(Error::Routing)));
    let mut p = pools(); p[1].weight_budget = 99;
    assert!(matches!(moe::Plan::new(moe_config(), &layers(), &p, &e), Err(Error::Budget)));
}
#[test]
fn moe_counts_routing_and_separates_weight_activation_traffic() -> Result<(), Error> {
    let c = moe_config(); let p = moe::Plan::new(c, &layers(), &pools(), &experts())?;
    assert_eq!(p.weight_bytes(d(44)), Some(100));
    let r = p.observe(c.session, c.router, c.actual_placement, d(48), 10, &observations())?;
    assert_eq!(r.activations, 10);
    assert_eq!(r.wire_weight_bytes, 100);
    assert_eq!(r.wire_activation_bytes, 48);
    Ok(())
}
#[test]
fn moe_rejects_missing_or_changed_router_and_counts() -> Result<(), Error> {
    let c = moe_config(); let p = moe::Plan::new(c, &layers(), &pools(), &experts())?;
    let mut obs = observations(); obs[1].activations = 1;
    assert_eq!(p.observe(c.session, c.router, c.actual_placement, d(48), 10, &obs),
        Err(Error::Routing));
    assert_eq!(p.observe(c.session, d(49), c.actual_placement, d(48), 10, &observations()),
        Err(Error::Drift));
    assert_eq!(p.observe(c.session, c.router, c.actual_placement, d(0), 10, &observations()),
        Err(Error::MissingEvidence));
    Ok(())
}
#[test]
fn moe_rejects_remote_weights_per_token_on_1gbe() -> Result<(), Error> {
    let c = moe_config(); let p = moe::Plan::new(c, &layers(), &pools(), &experts())?;
    let mut obs = observations(); obs[1].per_token_remote_weights = true;
    assert_eq!(p.observe(c.session, c.router, c.actual_placement, d(48), 10, &obs),
        Err(Error::TargetTopology));
    Ok(())
}
