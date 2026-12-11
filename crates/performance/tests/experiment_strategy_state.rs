use ai_performance::experiments::strategy_state::{Error, Session, kv, moe, speculative as spec};
use ai_performance::transport::Digest;

fn d(n: u8) -> Digest {
    [n; 32]
}
fn session() -> Session {
    Session {
        scope: d(1),
        session: d(2),
        model: d(3),
        runtime: d(4),
        placement: d(5),
        generation: 1,
    }
}
fn layout() -> kv::Layout {
    kv::Layout {
        session: session(),
        format: d(6),
        upstream_support: d(7),
        history: d(8),
        page_bytes: 64,
        max_pages: 2,
        max_bytes: 128,
        paging_opt_in: true,
    }
}
fn page(index: u32) -> kv::Page {
    kv::Page {
        index,
        content: d(9),
        allocated_bytes: 64,
    }
}

#[test]
fn kv_isolates_sessions_formats_and_generations() -> Result<(), Error> {
    let l = layout();
    let mut lease = kv::Lease::new(l)?;
    lease.record(l.session, l.format, page(0))?;
    let mut alien = l.session;
    alien.scope = d(11);
    assert_eq!(lease.lookup(alien, l.format, 0), Err(Error::Drift));
    alien = l.session;
    alien.generation += 1;
    assert_eq!(lease.lookup(alien, l.format, 0), Err(Error::Drift));
    assert_eq!(lease.lookup(l.session, d(12), 0), Err(Error::Drift));
    assert_eq!(lease.lookup(l.session, l.format, 0)?, Some(page(0)));
    Ok(())
}
#[test]
fn kv_budget_and_exact_eviction() -> Result<(), Error> {
    let l = layout();
    let mut lease = kv::Lease::new(l)?;
    lease.record(l.session, l.format, page(0))?;
    assert_eq!(
        lease.record(l.session, l.format, page(0)),
        Err(Error::Duplicate)
    );
    lease.record(l.session, l.format, page(1))?;
    assert_eq!(
        lease.record(l.session, l.format, page(2)),
        Err(Error::Budget)
    );
    assert_eq!(
        lease.evict(l.session, l.format, page(0), d(0)),
        Err(Error::Unconfirmed)
    );
    assert_eq!(lease.used_bytes(), 128);
    lease.evict(l.session, l.format, page(0), d(13))?;
    lease.record(l.session, l.format, page(2))?;
    assert_eq!(lease.page_count(), 2);
    Ok(())
}
#[test]
fn kv_loss_keeps_capacity_and_requires_new_generation() -> Result<(), Error> {
    let l = layout();
    let mut lease = kv::Lease::new(l)?;
    lease.record(l.session, l.format, page(0))?;
    lease.lost()?;
    assert_eq!(lease.state(), kv::State::Unknown);
    assert_eq!(lease.used_bytes(), 64);
    assert!(matches!(lease.reconstruct(l, l.history), Err(Error::Busy)));
    assert_eq!(
        lease.confirm_release(l.session, l.format, d(0)),
        Err(Error::Unconfirmed)
    );
    lease.confirm_release(l.session, l.format, d(14))?;
    assert_eq!(lease.used_bytes(), 0);
    assert!(matches!(lease.reconstruct(l, l.history), Err(Error::Drift)));
    let mut next = l;
    next.session.generation += 1;
    next.session.placement = d(15);
    let restored = lease.reconstruct(next, l.history)?;
    assert_eq!(restored.page_count(), 0);
    Ok(())
}
#[test]
fn kv_opt_in_and_upstream_evidence_are_required() {
    let mut l = layout();
    l.paging_opt_in = false;
    assert!(matches!(kv::Lease::new(l), Err(Error::Unsupported)));
    l.paging_opt_in = true;
    l.upstream_support = d(0);
    assert!(matches!(kv::Lease::new(l), Err(Error::Unsupported)));
}
fn configuration() -> spec::Configuration {
    spec::Configuration {
        session: session(),
        draft_model: d(20),
        draft_runtime: d(21),
        draft_device: d(22),
        target_device: d(23),
        tokenizer: d(24),
        sampling: d(25),
        compatibility_receipt: d(26),
        max_proposal: 4,
        opt_in: true,
    }
}
fn proposal() -> spec::Proposal {
    spec::Proposal {
        session: session(),
        step: 1,
        history: d(27),
        evidence: d(28),
        tokens: vec![10, 11, 12],
    }
}
fn verification() -> spec::Verification {
    let c = configuration();
    spec::Verification {
        session: c.session,
        step: 1,
        proposal: d(28),
        target_model: c.session.model,
        target_device: c.target_device,
        sampling: c.sampling,
        accepted_prefix: 2,
        target_token: Some(19),
        receipt: d(29),
        next_history: d(30),
        coordination_micros: 100,
    }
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
    let mut v = verification();
    v.target_device = d(31);
    assert_eq!(c.verify(v), Err(Error::Drift));
    v = verification();
    v.sampling = d(31);
    assert_eq!(c.verify(v), Err(Error::Drift));
    assert_eq!(c.counters().committed, 0);
    Ok(())
}
#[test]
fn speculative_requires_correction_and_bounded_prefix() -> Result<(), Error> {
    let mut c = spec::Coordinator::new(configuration(), d(27))?;
    c.propose(proposal())?;
    let mut v = verification();
    v.target_token = None;
    assert_eq!(c.verify(v), Err(Error::Invalid));
    v = verification();
    v.accepted_prefix = 4;
    assert_eq!(c.verify(v), Err(Error::Invalid));
    v = verification();
    v.accepted_prefix = 0;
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
    let mut config = configuration();
    config.opt_in = false;
    assert!(matches!(
        spec::Coordinator::new(config, d(27)),
        Err(Error::Unsupported)
    ));
    config.opt_in = true;
    let mut c = spec::Coordinator::new(config, d(27))?;
    let mut p = proposal();
    p.tokens = vec![1; 5];
    assert_eq!(c.propose(p), Err(Error::Invalid));
    Ok(())
}
fn moe_config() -> moe::Configuration {
    moe::Configuration {
        session: session(),
        architecture: d(40),
        router: d(41),
        upstream_support: d(42),
        actual_placement: d(43),
        target_1gbe: true,
        opt_in: true,
    }
}
fn layers() -> [moe::Layer; 1] {
    [moe::Layer {
        id: 2,
        experts: 2,
        top_k: 1,
    }]
}
fn pools() -> [moe::Pool; 2] {
    [
        moe::Pool {
            id: d(44),
            weight_budget: 100,
        },
        moe::Pool {
            id: d(45),
            weight_budget: 100,
        },
    ]
}
fn experts() -> [moe::Expert; 2] {
    [
        moe::Expert {
            id: moe::ExpertId {
                layer: 2,
                expert: 0,
            },
            pool: d(44),
            weights: d(46),
            bytes: 100,
            residency: moe::Residency::Resident,
        },
        moe::Expert {
            id: moe::ExpertId {
                layer: 2,
                expert: 1,
            },
            pool: d(45),
            weights: d(47),
            bytes: 100,
            residency: moe::Residency::Cached,
        },
    ]
}
fn observations() -> [moe::Observation; 2] {
    let e = experts();
    [
        moe::Observation {
            id: e[0].id,
            pool: e[0].pool,
            activations: 8,
            wire_weight_bytes: 0,
            wire_activation_bytes: 32,
            per_token_remote_weights: false,
        },
        moe::Observation {
            id: e[1].id,
            pool: e[1].pool,
            activations: 2,
            wire_weight_bytes: 100,
            wire_activation_bytes: 16,
            per_token_remote_weights: false,
        },
    ]
}
#[test]
fn moe_requires_all_experts_and_pool_budgets() {
    let e = experts();
    assert!(matches!(
        moe::Plan::new(moe_config(), &layers(), &pools(), &e[..1]),
        Err(Error::Routing)
    ));
    let mut p = pools();
    p[1].weight_budget = 99;
    assert!(matches!(
        moe::Plan::new(moe_config(), &layers(), &p, &e),
        Err(Error::Budget)
    ));
}
#[test]
fn moe_counts_routing_and_separates_weight_activation_traffic() -> Result<(), Error> {
    let c = moe_config();
    let p = moe::Plan::new(c, &layers(), &pools(), &experts())?;
    assert_eq!(p.weight_bytes(d(44)), Some(100));
    let r = p.observe(
        c.session,
        c.router,
        c.actual_placement,
        d(48),
        10,
        &observations(),
    )?;
    assert_eq!(r.activations, 10);
    assert_eq!(r.wire_weight_bytes, 100);
    assert_eq!(r.wire_activation_bytes, 48);
    Ok(())
}
#[test]
fn moe_rejects_missing_or_changed_router_and_counts() -> Result<(), Error> {
    let c = moe_config();
    let p = moe::Plan::new(c, &layers(), &pools(), &experts())?;
    let mut obs = observations();
    obs[1].activations = 1;
    assert_eq!(
        p.observe(c.session, c.router, c.actual_placement, d(48), 10, &obs),
        Err(Error::Routing)
    );
    assert_eq!(
        p.observe(
            c.session,
            d(49),
            c.actual_placement,
            d(48),
            10,
            &observations()
        ),
        Err(Error::Drift)
    );
    assert_eq!(
        p.observe(
            c.session,
            c.router,
            c.actual_placement,
            d(0),
            10,
            &observations()
        ),
        Err(Error::MissingEvidence)
    );
    Ok(())
}
#[test]
fn moe_rejects_remote_weights_per_token_on_1gbe() -> Result<(), Error> {
    let c = moe_config();
    let p = moe::Plan::new(c, &layers(), &pools(), &experts())?;
    let mut obs = observations();
    obs[1].per_token_remote_weights = true;
    assert_eq!(
        p.observe(c.session, c.router, c.actual_placement, d(48), 10, &obs),
        Err(Error::TargetTopology)
    );
    Ok(())
}

use ai_performance::experiments::strategy_state::pipeline as pipe;
fn pipeline_config() -> pipe::Config {
    pipe::Config {
        scope: d(1),
        model: d(3),
        runtime: d(4),
        placement: d(5),
        dense_architecture: d(60),
        upstream_stage_support: d(61),
        f23a_failure: d(62),
        route_evidence: d(63),
        reservation: d(64),
        total_layers: 4,
        max_batches: 2,
        max_rounds: 3,
        max_input_bytes: 64,
        opt_in: true,
    }
}
fn stages() -> [pipe::Stage; 2] {
    [
        pipe::Stage {
            node: d(65),
            first_layer: 0,
            end_layer: 2,
            weights: d(66),
            resident_weights_receipt: d(67),
            resident_kv_receipt: d(68),
            max_output_bytes: 64,
            output_slots: 1,
            output_budget_bytes: 64,
        },
        pipe::Stage {
            node: d(69),
            first_layer: 2,
            end_layer: 4,
            weights: d(70),
            resident_weights_receipt: d(71),
            resident_kv_receipt: d(72),
            max_output_bytes: 64,
            output_slots: 1,
            output_budget_bytes: 64,
        },
    ]
}
fn input(id: u8, history: u8) -> pipe::Input {
    let mut s = session();
    s.session = d(id);
    pipe::Input {
        session: s,
        history: d(history),
        payload: pipe::Payload {
            content: d(80),
            bytes: 16,
        },
    }
}
fn stage_receipt(t: pipe::Task, id: u8) -> pipe::Receipt {
    pipe::Receipt {
        task: t,
        output: pipe::Payload {
            content: d(id),
            bytes: 32,
        },
        evidence: d(id + 20),
        elapsed_micros: 10,
        wire_bytes: 40,
        input_released: true,
        weights_and_kv_resident: true,
    }
}
#[test]
fn pipeline_requires_dense_contiguous_layers_and_f23a_gate() {
    let mut c = pipeline_config();
    let mut s = stages();
    s[1].first_layer = 3;
    assert!(matches!(pipe::Scheduler::new(c, &s), Err(Error::Invalid)));
    c.f23a_failure = d(0);
    assert!(matches!(
        pipe::Scheduler::new(c, &stages()),
        Err(Error::Unsupported)
    ));
}
#[test]
fn pipeline_reserves_credit_and_prioritizes_downstream() -> Result<(), Error> {
    let mut p = pipe::Scheduler::new(pipeline_config(), &stages())?;
    p.submit(1, input(90, 91))?;
    p.submit(2, input(92, 93))?;
    let a = p.dispatch()?.ok_or(Error::Unknown)?;
    assert_eq!((a.batch, a.stage), (1, 0));
    assert_eq!(p.credit(0), Some((1, 64)));
    assert_eq!(p.dispatch()?, None);
    assert_eq!(p.complete(stage_receipt(a, 100))?, None);
    assert_eq!(p.credit(0), Some((1, 32)));
    let b = p.dispatch()?.ok_or(Error::Unknown)?;
    assert_eq!((b.batch, b.stage), (1, 1));
    assert_eq!(p.dispatch()?, None);
    let out = p.complete(stage_receipt(b, 101))?.ok_or(Error::Unknown)?;
    assert_eq!(p.credit(0), Some((0, 0)));
    assert_eq!(p.credit(1), Some((1, 32)));
    let c = p.dispatch()?.ok_or(Error::Unknown)?;
    assert_eq!((c.batch, c.stage), (2, 0));
    p.complete(stage_receipt(c, 102))?;
    assert_eq!(p.dispatch()?, None); // final logits still retained
    p.commit(pipe::Commit {
        output: out,
        target_receipt: d(130),
        next_history: d(131),
        output_released: true,
        finished: true,
    })?;
    let d = p.dispatch()?.ok_or(Error::Unknown)?;
    assert_eq!((d.batch, d.stage), (2, 1));
    Ok(())
}
#[test]
fn pipeline_overlaps_stages_when_output_slots_allow() -> Result<(), Error> {
    let mut s = stages();
    s[0].output_slots = 2;
    s[0].output_budget_bytes = 128;
    let mut p = pipe::Scheduler::new(pipeline_config(), &s)?;
    p.submit(1, input(90, 91))?;
    p.submit(2, input(92, 93))?;
    let a = p.dispatch()?.ok_or(Error::Unknown)?;
    p.complete(stage_receipt(a, 100))?;
    let b = p.dispatch()?.ok_or(Error::Unknown)?;
    let c = p.dispatch()?.ok_or(Error::Unknown)?;
    assert_eq!((b.batch, b.stage), (1, 1));
    assert_eq!((c.batch, c.stage), (2, 0));
    assert_eq!(p.credit(0), Some((2, 96)));
    p.complete(stage_receipt(c, 102))?;
    p.complete(stage_receipt(b, 101))?;
    assert_eq!(p.credit(0), Some((1, 32)));
    Ok(())
}
#[test]
fn pipeline_decode_requires_target_commit_and_same_generation() -> Result<(), Error> {
    let mut p = pipe::Scheduler::new(pipeline_config(), &stages())?;
    p.submit(1, input(90, 91))?;
    let a = p.dispatch()?.ok_or(Error::Unknown)?;
    p.complete(stage_receipt(a, 100))?;
    let b = p.dispatch()?.ok_or(Error::Unknown)?;
    let out = p.complete(stage_receipt(b, 101))?.ok_or(Error::Unknown)?;
    assert_eq!(p.decode(1, input(90, 131)), Err(Error::Busy));
    p.commit(pipe::Commit {
        output: out,
        target_receipt: d(130),
        next_history: d(131),
        output_released: true,
        finished: false,
    })?;
    let mut i = input(90, 131);
    i.session.generation += 1;
    assert_eq!(p.decode(1, i), Err(Error::Drift));
    p.decode(1, input(90, 131))?;
    let t = p.dispatch()?.ok_or(Error::Unknown)?;
    assert_eq!(t.phase, pipe::Phase::Decode);
    assert_eq!(t.round, 1);
    Ok(())
}
#[test]
fn pipeline_loss_retains_credits_until_authenticated_release() -> Result<(), Error> {
    let mut p = pipe::Scheduler::new(pipeline_config(), &stages())?;
    p.submit(1, input(90, 91))?;
    let t = p.dispatch()?.ok_or(Error::Unknown)?;
    let mut r = stage_receipt(t, 100);
    r.input_released = false;
    assert_eq!(p.complete(r), Err(Error::Unconfirmed));
    assert_eq!(p.state(), pipe::State::Unknown);
    assert_eq!(p.credit(0), Some((1, 64)));
    assert_eq!(p.dispatch(), Err(Error::WrongState));
    assert_eq!(p.release(d(64), d(150), false), Err(Error::Unconfirmed));
    p.release(d(64), d(150), true)?;
    assert_eq!(p.credit(0), Some((0, 0)));
    assert_eq!(p.state(), pipe::State::Released);
    Ok(())
}

use ai_performance::experiments::strategy_state::{
    kv_execution as ke, moe_routing as mr, spec_execution as se,
};
#[test]
fn kv_execution_accounts_pending_before_physical_allocation() -> Result<(), Error> {
    let l = layout();
    let mut c = ke::Controller::new(l, d(100))?;
    let a = c.allocate(0, 64)?;
    let b = c.allocate(1, 64)?;
    assert_eq!(c.reserved_bytes()?, 128);
    assert_eq!(c.allocate(2, 64), Err(Error::Budget));
    c.allocated(ke::Allocated {
        request: a,
        page: page(0),
        receipt: d(101),
    })?;
    assert_eq!(c.reserved_bytes()?, 128);
    c.allocation_absent(b, d(102))?;
    let e = c.evict(0)?;
    assert_eq!(c.lookup(0), Err(Error::Busy));
    assert_eq!(c.reserved_bytes()?, 64);
    c.evicted(e, d(103))?;
    assert_eq!(c.reserved_bytes()?, 0);
    Ok(())
}
#[test]
fn kv_execution_quarantines_ambiguous_allocation_and_requires_release() -> Result<(), Error> {
    let l = layout();
    let mut c = ke::Controller::new(l, d(100))?;
    let a = c.allocate(0, 64)?;
    let mut p = page(0);
    p.allocated_bytes = 65;
    assert_eq!(
        c.allocated(ke::Allocated {
            request: a,
            page: p,
            receipt: d(101)
        }),
        Err(Error::Drift)
    );
    assert_eq!(c.state(), ke::State::Unknown);
    assert_eq!(c.reserved_bytes()?, 64);
    assert_eq!(
        c.release(l.session, d(100), d(102), false),
        Err(Error::Unconfirmed)
    );
    c.release(l.session, d(100), d(102), true)?;
    assert_eq!(c.reserved_bytes()?, 0);
    Ok(())
}
#[test]
fn kv_execution_rebuild_requires_replayed_history_and_new_generation() -> Result<(), Error> {
    let l = layout();
    let mut c = ke::Controller::new(l, d(100))?;
    c.stop()?;
    c.release(l.session, d(100), d(101), true)?;
    let mut next = l;
    next.session.generation += 1;
    next.history = d(104);
    let r = c.rebuild(next, d(105), d(106), 10, 100, 120)?;
    assert_eq!(c.lookup(0), Err(Error::Busy));
    let a = c.allocate_rebuild(0, 64, 101)?;
    c.allocated_rebuild(
        ke::Allocated {
            request: a,
            page: page(0),
            receipt: d(107),
        },
        102,
    )?;
    c.rebuilt(
        ke::Rebuilt {
            request: r,
            history: next.history,
            replayed_tokens: 10,
            elapsed_micros: 50,
            receipt: d(108),
            quality_receipt: d(109),
        },
        110,
    )?;
    assert_eq!(c.state(), ke::State::Open);
    assert_eq!(c.lookup(0)?, Some(page(0)));
    Ok(())
}
struct SpecAuthority(bool);
impl se::Authority for SpecAuthority {
    fn draft(&mut self, _: &se::Draft) -> bool {
        self.0
    }
    fn target(&mut self, _: &se::Target) -> bool {
        self.0
    }
    fn resync(&mut self, _: &se::Resync) -> bool {
        self.0
    }
}
#[test]
fn speculative_cycle_releases_only_after_target_and_draft_resync() -> Result<(), Error> {
    let mut c = se::Cycle::new(configuration(), d(27), d(100), 3, 100, 120)?;
    let mut auth = SpecAuthority(true);
    let r = c.begin(100)?;
    assert_eq!(r.max_proposal, 2);
    let mut p = proposal();
    p.tokens.truncate(2);
    c.drafted(
        se::Draft {
            request: r,
            proposal: p,
            receipt: d(101),
        },
        &mut auth,
        101,
    )?;
    let v = verification();
    c.target(
        se::Target {
            request: r,
            verification: v,
            terminal: false,
            target_receipt: d(102),
        },
        &mut auth,
        102,
    )?;
    assert_eq!(c.state(), se::State::Resyncing);
    assert_eq!(c.begin(103), Err(Error::Busy));
    let output = c.resynced(
        se::Resync {
            request: r,
            target_receipt: d(102),
            history: v.next_history,
            receipt: d(103),
        },
        &mut auth,
        103,
    )?;
    assert_eq!(output.tokens, vec![10, 11, 19]);
    assert_eq!(c.state(), se::State::Complete);
    Ok(())
}

#[test]
fn speculative_cycle_rejects_untrusted_target_and_output_overrun() -> Result<(), Error> {
    let mut c = se::Cycle::new(configuration(), d(27), d(100), 1, 100, 120)?;
    let mut auth = SpecAuthority(true);
    let r = c.begin(100)?;
    let mut p = proposal();
    p.tokens.truncate(1);
    c.drafted(
        se::Draft {
            request: r,
            proposal: p,
            receipt: d(101),
        },
        &mut auth,
        101,
    )?;
    let mut v = verification();
    v.accepted_prefix = 1;
    assert_eq!(
        c.target(
            se::Target {
                request: r,
                verification: v,
                terminal: false,
                target_receipt: d(102)
            },
            &mut auth,
            102
        ),
        Err(Error::Unconfirmed)
    );
    assert_eq!(c.state(), se::State::Unknown);
    Ok(())
}
#[test]
fn speculative_cycle_lost_resync_cannot_replay_or_release() -> Result<(), Error> {
    let mut c = se::Cycle::new(configuration(), d(27), d(100), 4, 100, 120)?;
    let mut auth = SpecAuthority(true);
    let r = c.begin(100)?;
    c.drafted(
        se::Draft {
            request: r,
            proposal: proposal(),
            receipt: d(101),
        },
        &mut auth,
        101,
    )?;
    c.target(
        se::Target {
            request: r,
            verification: verification(),
            terminal: false,
            target_receipt: d(102),
        },
        &mut auth,
        102,
    )?;
    auth.0 = false;
    assert_eq!(
        c.resynced(
            se::Resync {
                request: r,
                target_receipt: d(102),
                history: d(30),
                receipt: d(103)
            },
            &mut auth,
            103
        ),
        Err(Error::Unconfirmed)
    );
    assert_eq!(c.state(), se::State::Unknown);
    assert_eq!(c.begin(104), Err(Error::Busy));
    Ok(())
}
struct RouterAuthority(bool);
impl mr::Authority for RouterAuthority {
    fn verify(
        &mut self,
        _: mr::Context,
        _: &[mr::Route],
        _: &[mr::Route],
        _: &[moe::Observation],
    ) -> bool {
        self.0
    }
}
fn routes() -> Vec<mr::Route> {
    (0..10)
        .map(|token| mr::Route {
            token,
            layer: 2,
            input: d(100 + token as u8),
            selected: vec![mr::Selected {
                expert: if token < 8 { 0 } else { 1 },
                gate_bits: 1f32.to_bits(),
            }],
        })
        .collect()
}
fn route_context() -> mr::Context {
    let c = moe_config();
    mr::Context {
        session: c.session,
        router: c.router,
        placement: c.actual_placement,
        corpus: d(110),
        reference_receipt: d(111),
        candidate_receipt: d(112),
    }
}
#[test]
fn moe_token_routes_detect_swaps_with_identical_aggregate_counts() -> Result<(), Error> {
    let p = moe::Plan::new(moe_config(), &layers(), &pools(), &experts())?;
    let r = routes();
    let mut c = r.clone();
    c[0].selected[0].expert = 1;
    c[8].selected[0].expert = 0;
    assert_eq!(
        mr::compare(
            &p,
            route_context(),
            10,
            &r,
            &c,
            &observations(),
            &mut RouterAuthority(true)
        ),
        Err(Error::Routing)
    );
    let s = mr::compare(
        &p,
        route_context(),
        10,
        &r,
        &r,
        &observations(),
        &mut RouterAuthority(true),
    )?;
    assert_eq!(s.distinct_activated_experts, 2);
    assert_eq!(s.report.activations, 10);
    Ok(())
}
#[test]
fn moe_token_routes_require_original_gate_values_and_authentication() -> Result<(), Error> {
    let p = moe::Plan::new(moe_config(), &layers(), &pools(), &experts())?;
    let r = routes();
    let mut c = r.clone();
    c[0].selected[0].gate_bits = 0.5f32.to_bits();
    assert_eq!(
        mr::compare(
            &p,
            route_context(),
            10,
            &r,
            &c,
            &observations(),
            &mut RouterAuthority(true)
        ),
        Err(Error::Routing)
    );
    assert_eq!(
        mr::compare(
            &p,
            route_context(),
            10,
            &r,
            &r,
            &observations(),
            &mut RouterAuthority(false)
        ),
        Err(Error::Unconfirmed)
    );
    Ok(())
}

#[test]
fn pipeline_retains_inputs_and_final_credit_when_commit_is_invalid() -> Result<(), Error> {
    let mut p = pipe::Scheduler::new(pipeline_config(), &stages())?;
    p.submit(1, input(90, 91))?;
    p.submit(2, input(92, 93))?;
    assert_eq!(p.input_credit(), (32, 128));
    assert_eq!(p.planned_receipts(), 6);
    let a = p.dispatch()?.ok_or(Error::Unknown)?;
    assert_eq!(p.input_credit(), (32, 128));
    p.complete(stage_receipt(a, 100))?;
    assert_eq!(p.input_credit(), (16, 128));
    let b = p.dispatch()?.ok_or(Error::Unknown)?;
    let out = p.complete(stage_receipt(b, 101))?.ok_or(Error::Unknown)?;
    assert_eq!(
        p.commit(pipe::Commit {
            output: out,
            target_receipt: d(130),
            next_history: d(131),
            output_released: false,
            finished: true
        }),
        Err(Error::Unconfirmed)
    );
    assert_eq!(p.state(), pipe::State::Unknown);
    assert_eq!(p.credit(1), Some((1, 32)));
    assert_eq!(p.input_credit(), (16, 128));
    p.release(d(64), d(150), true)?;
    assert_eq!(p.input_credit(), (0, 128));
    Ok(())
}
#[test]
fn pipeline_does_not_dispatch_two_stages_on_same_node() -> Result<(), Error> {
    let mut c = pipeline_config();
    c.total_layers = 6;
    let mut s = stages().to_vec();
    s[0].output_slots = 2;
    s[0].output_budget_bytes = 128;
    s[1].node = s[0].node;
    s.push(pipe::Stage {
        node: d(73),
        first_layer: 4,
        end_layer: 6,
        weights: d(74),
        resident_weights_receipt: d(75),
        resident_kv_receipt: d(76),
        max_output_bytes: 64,
        output_slots: 1,
        output_budget_bytes: 64,
    });
    let mut p = pipe::Scheduler::new(c, &s)?;
    p.submit(1, input(90, 91))?;
    p.submit(2, input(92, 93))?;
    let a = p.dispatch()?.ok_or(Error::Unknown)?;
    p.complete(stage_receipt(a, 100))?;
    let b = p.dispatch()?.ok_or(Error::Unknown)?;
    assert_eq!(b.stage, 1);
    assert_eq!(p.dispatch()?, None);
    p.complete(stage_receipt(b, 101))?;
    let c = p.dispatch()?.ok_or(Error::Unknown)?;
    assert_eq!(c.stage, 2);
    let d = p.dispatch()?.ok_or(Error::Unknown)?;
    assert_eq!(d.stage, 0);
    assert_eq!(d.batch, 2);
    Ok(())
}
#[test]
fn kv_no_effect_mismatch_fences_pending_bytes() -> Result<(), Error> {
    let mut c = ke::Controller::new(layout(), d(100))?;
    let a = c.allocate(0, 64)?;
    let mut wrong = a;
    wrong.serial += 1;
    assert_eq!(c.allocation_absent(wrong, d(101)), Err(Error::Drift));
    assert_eq!(c.state(), ke::State::Unknown);
    assert_eq!(c.reserved_bytes()?, 64);
    c.release(layout().session, d(100), d(102), true)?;
    assert_eq!(c.reserved_bytes()?, 0);
    Ok(())
}
#[test]
fn kv_rebuild_rejects_reuse_of_any_previous_reservation() -> Result<(), Error> {
    let l = layout();
    let mut c = ke::Controller::new(l, d(100))?;
    c.stop()?;
    c.release(l.session, d(100), d(101), true)?;
    let mut next = l;
    next.session.generation += 1;
    let r = c.rebuild(next, d(105), d(106), 10, 100, 120)?;
    let a = c.allocate_rebuild(0, 64, 101)?;
    c.allocated_rebuild(
        ke::Allocated {
            request: a,
            page: page(0),
            receipt: d(107),
        },
        102,
    )?;
    c.rebuilt(
        ke::Rebuilt {
            request: r,
            history: next.history,
            replayed_tokens: 10,
            elapsed_micros: 50,
            receipt: d(108),
            quality_receipt: d(109),
        },
        110,
    )?;
    c.stop()?;
    c.release(next.session, d(105), d(110), true)?;
    next.session.generation += 1;
    assert_eq!(
        c.rebuild(next, d(100), d(111), 10, 120, 140),
        Err(Error::Duplicate)
    );
    assert_eq!(c.state(), ke::State::Released);
    Ok(())
}
#[test]
fn speculative_cycle_distinguishes_target_commit_from_released_tokens() -> Result<(), Error> {
    let mut c = se::Cycle::new(configuration(), d(27), d(100), 4, 100, 120)?;
    let mut auth = SpecAuthority(true);
    let r = c.begin(100)?;
    c.drafted(
        se::Draft {
            request: r,
            proposal: proposal(),
            receipt: d(101),
        },
        &mut auth,
        102,
    )?;
    c.target(
        se::Target {
            request: r,
            verification: verification(),
            terminal: false,
            target_receipt: d(102),
        },
        &mut auth,
        103,
    )?;
    assert_eq!(c.counters().committed, 3);
    assert_eq!(c.delivered_tokens(), 0);
    assert_eq!(
        c.resynced(
            se::Resync {
                request: r,
                target_receipt: d(102),
                history: d(30),
                receipt: d(103)
            },
            &mut auth,
            102
        ),
        Err(Error::Unconfirmed)
    );
    assert_eq!(c.state(), se::State::Unknown);
    assert_eq!(c.delivered_tokens(), 0);
    Ok(())
}
#[test]
fn speculative_cycle_rejects_reused_core_receipt_across_steps() -> Result<(), Error> {
    let mut c = se::Cycle::new(configuration(), d(27), d(100), 8, 100, 120)?;
    let mut auth = SpecAuthority(true);
    let r = c.begin(100)?;
    c.drafted(
        se::Draft {
            request: r,
            proposal: proposal(),
            receipt: d(101),
        },
        &mut auth,
        101,
    )?;
    c.target(
        se::Target {
            request: r,
            verification: verification(),
            terminal: false,
            target_receipt: d(102),
        },
        &mut auth,
        102,
    )?;
    c.resynced(
        se::Resync {
            request: r,
            target_receipt: d(102),
            history: d(30),
            receipt: d(103),
        },
        &mut auth,
        103,
    )?;
    assert_eq!(c.delivered_tokens(), 3);
    let r = c.begin(104)?;
    let mut p = proposal();
    p.step = 2;
    p.history = d(30);
    p.evidence = d(104);
    c.drafted(
        se::Draft {
            request: r,
            proposal: p,
            receipt: d(105),
        },
        &mut auth,
        105,
    )?;
    let mut v = verification();
    v.step = 2;
    v.proposal = d(104);
    v.next_history = d(106);
    assert_eq!(
        c.target(
            se::Target {
                request: r,
                verification: v,
                terminal: false,
                target_receipt: d(107)
            },
            &mut auth,
            106
        ),
        Err(Error::Unconfirmed)
    );
    assert_eq!(c.delivered_tokens(), 3);
    assert_eq!(c.state(), se::State::Unknown);
    Ok(())
}

struct PipelineAuthority {
    live: bool,
    effect: bool,
    cleanup: bool,
}
impl pipe::Authority for PipelineAuthority {
    fn admit(&mut self, _: pipe::Config, _: &[pipe::Stage], _: u64) -> bool {
        self.live
    }
    fn input(&mut self, _: Digest, _: u32, _: pipe::Input, _: pipe::Phase) -> bool {
        self.effect
    }
    fn dispatch(&mut self, _: pipe::Task) -> bool {
        self.effect
    }
    fn complete(&mut self, _: pipe::Receipt) -> bool {
        self.effect
    }
    fn commit(&mut self, _: Digest, _: pipe::Commit) -> bool {
        self.effect
    }
    fn cleanup(&mut self, _: Digest, _: Digest) -> bool {
        self.cleanup
    }
}
fn pipeline_authority() -> PipelineAuthority {
    PipelineAuthority {
        live: true,
        effect: true,
        cleanup: true,
    }
}
#[test]
fn authenticated_pipeline_dispatches_and_commits_exact_microbatch() -> Result<(), Error> {
    let mut a = pipeline_authority();
    let mut p = pipe::Authenticated::new(pipeline_config(), &stages(), 100, 120, &mut a)?;
    p.submit(1, input(90, 91), 101, &mut a)?;
    let t = p.dispatch(102, &mut a)?.ok_or(Error::Unknown)?;
    assert_eq!(p.pending(), vec![t]);
    assert_eq!(p.complete(stage_receipt(t, 100), 103, &mut a)?, None);
    let next = p.dispatch(104, &mut a)?.ok_or(Error::Unknown)?;
    let out = p
        .complete(stage_receipt(next, 101), 105, &mut a)?
        .ok_or(Error::Unknown)?;
    p.commit(
        pipe::Commit {
            output: out,
            target_receipt: d(130),
            next_history: d(131),
            output_released: true,
            finished: true,
        },
        106,
        &mut a,
    )?;
    assert_eq!(p.counters().rounds_committed, 1);
    p.drain()?;
    p.release(d(150), &mut a)?;
    assert_eq!(p.state(), pipe::State::Released);
    Ok(())
}
#[test]
fn authenticated_pipeline_revocation_preserves_exact_pending_task_and_credit() -> Result<(), Error>
{
    let mut a = pipeline_authority();
    let mut p = pipe::Authenticated::new(pipeline_config(), &stages(), 100, 120, &mut a)?;
    p.submit(1, input(90, 91), 101, &mut a)?;
    let t = p.dispatch(102, &mut a)?.ok_or(Error::Unknown)?;
    a.live = false;
    assert_eq!(
        p.complete(stage_receipt(t, 100), 103, &mut a),
        Err(Error::Unconfirmed)
    );
    assert_eq!(p.state(), pipe::State::Unknown);
    assert_eq!(p.pending(), vec![t]);
    assert_eq!(p.credit(0), Some((1, 64)));
    a.cleanup = false;
    assert_eq!(p.release(d(150), &mut a), Err(Error::Unconfirmed));
    a.cleanup = true;
    p.release(d(150), &mut a)?;
    assert!(p.pending().is_empty());
    assert_eq!(p.credit(0), Some((0, 0)));
    Ok(())
}
#[test]
fn authenticated_pipeline_expiry_and_unauthenticated_commit_do_not_release_logits()
-> Result<(), Error> {
    let mut a = pipeline_authority();
    let mut p = pipe::Authenticated::new(pipeline_config(), &stages(), 100, 120, &mut a)?;
    p.submit(1, input(90, 91), 101, &mut a)?;
    let t = p.dispatch(102, &mut a)?.ok_or(Error::Unknown)?;
    p.complete(stage_receipt(t, 100), 103, &mut a)?;
    let next = p.dispatch(104, &mut a)?.ok_or(Error::Unknown)?;
    let out = p
        .complete(stage_receipt(next, 101), 105, &mut a)?
        .ok_or(Error::Unknown)?;
    a.effect = false;
    assert_eq!(
        p.commit(
            pipe::Commit {
                output: out,
                target_receipt: d(130),
                next_history: d(131),
                output_released: true,
                finished: true
            },
            106,
            &mut a
        ),
        Err(Error::Unconfirmed)
    );
    assert_eq!(p.credit(1), Some((1, 32)));
    assert_eq!(p.state(), pipe::State::Unknown);
    let mut a = pipeline_authority();
    let mut p = pipe::Authenticated::new(pipeline_config(), &stages(), 100, 120, &mut a)?;
    p.submit(1, input(90, 91), 101, &mut a)?;
    let t = p.dispatch(102, &mut a)?.ok_or(Error::Unknown)?;
    assert!(p.expire(120));
    assert!(!p.expire(121));
    assert_eq!(p.pending(), vec![t]);
    assert_eq!(
        p.complete(stage_receipt(t, 100), 121, &mut a),
        Err(Error::WrongState)
    );
    Ok(())
}

#[test]
fn kv_rebuild_expiry_retains_pending_pages_and_blocks_untimed_calls() -> Result<(), Error> {
    let l = layout();
    let mut c = ke::Controller::new(l, d(100))?;
    c.stop()?;
    c.release(l.session, d(100), d(101), true)?;
    let mut next = l;
    next.session.generation += 1;
    next.history = d(104);
    let r = c.rebuild(next, d(105), d(106), 10, 100, 120)?;
    assert_eq!(c.allocate(0, 64), Err(Error::WrongState));
    let a = c.allocate_rebuild(0, 64, 101)?;
    assert_eq!(c.expire_rebuild(120), Some(r));
    assert_eq!(c.expire_rebuild(121), None);
    assert_eq!(c.pending_operations(), (vec![a], vec![], Some(r)));
    assert_eq!(c.reserved_bytes()?, 64);
    assert_eq!(
        c.allocated_rebuild(
            ke::Allocated {
                request: a,
                page: page(0),
                receipt: d(107)
            },
            121
        ),
        Err(Error::WrongState)
    );
    c.release(next.session, d(105), d(108), true)?;
    assert_eq!(c.reserved_bytes()?, 0);
    Ok(())
}
#[test]
fn speculative_cycle_completion_requires_resync_and_expiry_fences() -> Result<(), Error> {
    let mut auth = SpecAuthority(true);
    let mut c = se::Cycle::new(configuration(), d(27), d(100), 3, 100, 120)?;
    let r = c.begin(100)?;
    let mut p = proposal();
    p.tokens.truncate(2);
    c.drafted(
        se::Draft {
            request: r,
            proposal: p.clone(),
            receipt: d(101),
        },
        &mut auth,
        101,
    )?;
    let v = verification();
    c.target(
        se::Target {
            request: r,
            verification: v,
            terminal: false,
            target_receipt: d(102),
        },
        &mut auth,
        102,
    )?;
    assert!(c.expire(120));
    assert_eq!(c.pending(), Some(r));
    assert!(matches!(c.into_completed(), Err(Error::Unconfirmed)));
    let mut c = se::Cycle::new(configuration(), d(27), d(100), 3, 100, 120)?;
    let r = c.begin(100)?;
    c.drafted(
        se::Draft {
            request: r,
            proposal: p,
            receipt: d(101),
        },
        &mut auth,
        101,
    )?;
    c.target(
        se::Target {
            request: r,
            verification: v,
            terminal: false,
            target_receipt: d(102),
        },
        &mut auth,
        102,
    )?;
    c.resynced(
        se::Resync {
            request: r,
            target_receipt: d(102),
            history: v.next_history,
            receipt: d(103),
        },
        &mut auth,
        103,
    )?;
    let done = c.into_completed()?;
    assert_eq!(done.counters().committed, 3);
    assert_eq!(done.reservation(), d(100));
    Ok(())
}
#[test]
fn moe_verified_routing_requires_original_router_evidence() -> Result<(), Error> {
    let p = moe::Plan::new(moe_config(), &layers(), &pools(), &experts())?;
    let r = routes();
    let c = route_context();
    assert!(matches!(
        mr::verify_routing(
            &p,
            c,
            10,
            &r,
            &r,
            &observations(),
            &mut RouterAuthority(false)
        ),
        Err(Error::Unconfirmed)
    ));
    let v = mr::verify_routing(
        &p,
        c,
        10,
        &r,
        &r,
        &observations(),
        &mut RouterAuthority(true),
    )?;
    assert_eq!(v.context(), c);
    assert_eq!(v.summary().report.activations, 10);
    Ok(())
}
