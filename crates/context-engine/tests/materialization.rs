#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_context_engine::{self as c, selection as s};
use ai_domain::{ConversationId, EvidenceId, Observation, OwnerId, WorkspaceId};
use s::assembly::{ContentSource, Fragment, Limits, PromptCodec};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

fn ev(id: &str) -> EvidenceId {
    EvidenceId::parse(id).unwrap()
}
fn hash(bytes: &[u8]) -> c::Hash {
    Sha256::digest(bytes).into()
}
fn scope() -> c::Scope {
    c::Scope {
        owner: OwnerId::parse("owner").unwrap(),
        workspace: WorkspaceId::parse("ws").unwrap(),
        project: None,
        conversation: ConversationId::parse("chat").unwrap(),
    }
}
fn binding() -> c::Binding {
    c::Binding {
        model: [1; 32],
        tokenizer: [2; 32],
        template_and_tools: [3; 32],
    }
}
fn limits() -> Limits {
    Limits {
        fragment_bytes: 64,
        total_source_bytes: 128,
        prompt_bytes: 256,
    }
}
fn item(id: &str, category: c::Category, bytes: &[u8]) -> c::Item {
    c::Item {
        id: id.into(),
        category,
        content: hash(bytes),
        origin: ev("origin"),
        bytes: bytes.len() as u64,
        pinned: false,
        critical: false,
        confidentiality: c::Confidentiality::LocalOnly,
        sources: vec![],
        tokens: Observation::Unknown,
    }
}
struct Source {
    data: BTreeMap<String, Vec<u8>>,
    reads: usize,
    deny: bool,
}
impl ContentSource for Source {
    fn read(
        &mut self,
        scope_arg: &c::Scope,
        item: &c::Item,
        max: usize,
    ) -> Result<Vec<u8>, c::Error> {
        assert_eq!(scope_arg, &scope());
        self.reads += 1;
        if self.deny {
            return Err(c::Error::Protected);
        }
        let bytes = self.data.get(&item.id).ok_or(c::Error::Missing)?;
        if bytes.len() > max {
            return Err(c::Error::Capacity);
        }
        Ok(bytes.clone())
    }
}
// Fixture only: bytes are counted as synthetic units; not a model tokenizer.
struct Codec {
    binding: c::Binding,
    calls: usize,
    fail: bool,
}
impl PromptCodec for Codec {
    fn binding(&self) -> c::Binding {
        self.binding
    }
    fn render(&mut self, parts: &[Fragment], max: usize) -> Result<Vec<u8>, c::Error> {
        let mut result = b"BEGIN:".to_vec();
        for part in parts {
            result.extend(&part.bytes);
            result.push(b'|');
        }
        if result.len() > max {
            return Err(c::Error::Capacity);
        }
        Ok(result)
    }
    fn count(&mut self, prompt: &[u8]) -> Result<(u64, EvidenceId), c::Error> {
        self.calls += 1;
        if self.fail {
            return Err(c::Error::UnknownCount);
        }
        Ok((prompt.len() as u64, ev("fixture-count")))
    }
}
fn fixture() -> (s::Session, Source, Codec) {
    let items = vec![
        item("system", c::Category::System, b"rules"),
        item("history", c::Category::History, b"long history"),
    ];
    let hints = items
        .iter()
        .map(|i| s::Hint {
            id: i.id.clone(),
            content: i.content,
            revision: None,
            priority: s::Priority::Normal,
            last_used_turn: 1,
            dependencies: vec![],
            terms: vec![],
            may_exclude: i.category == c::Category::History,
            evidence: ev("classify"),
        })
        .collect();
    let ledger = c::Ledger::new(
        scope(),
        binding(),
        c::Budget {
            window: 100,
            output_reserve: 10,
            margin: 10,
        },
        items,
    )
    .unwrap();
    let session = s::Session::new(ledger, [4; 32], [5; 32], 1, hints).unwrap();
    let source = Source {
        data: BTreeMap::from([
            ("system".into(), b"rules".to_vec()),
            ("history".into(), b"long history".to_vec()),
        ]),
        reads: 0,
        deny: false,
    };
    (
        session,
        source,
        Codec {
            binding: binding(),
            calls: 0,
            fail: false,
        },
    )
}
fn review(session: &s::Session, rendered: &s::assembly::Rendered) -> s::AssemblyReview {
    let receipt = rendered.receipt();
    let Observation::Measured { value, evidence } = &receipt.total else {
        panic!("fixture count")
    };
    s::AssemblyReview {
        scope: scope(),
        instance: session.instance(),
        snapshot: session.current().fingerprint(),
        workspace_revision: [4; 32],
        policy_revision: [5; 32],
        binding: binding(),
        grants: session
            .current()
            .active()
            .iter()
            .map(|id| s::Grant {
                id: id.clone(),
                content: session.item(id).unwrap().content,
                evidence: ev(&format!("grant-{id}")),
            })
            .collect(),
        serialized_prompt: receipt.serialized_prompt,
        input_tokens: *value,
        count_evidence: evidence.clone(),
        evidence: ev("review"),
        issued_ms: 0,
        expires_ms: 100,
    }
}
#[test]
fn materializes_order_and_counts_template_overhead_then_admits_same_bytes() {
    let (mut session, mut source, mut codec) = fixture();
    assert_eq!(session.occupancy().unwrap().basis_points, None);
    let rendered = session
        .render_current(&mut source, &mut codec, limits(), c::Activity::Idle)
        .unwrap();
    session
        .record_rendered(&rendered, c::Activity::Idle)
        .unwrap();
    let expected = b"BEGIN:rules|long history|";
    assert_eq!(rendered.receipt().serialized_prompt, hash(expected));
    let occupancy = session.occupancy().unwrap();
    assert_eq!(occupancy.effective_input, 80);
    assert_eq!(occupancy.measured_input, Some(expected.len() as u64));
    assert_eq!(
        occupancy.basis_points,
        Some(expected.len() as u128 * 10_000 / 80)
    );
    let review = review(&session, &rendered);
    let prompt = session
        .admit_rendered_local(rendered, &review, 1, true, c::Activity::Idle)
        .unwrap();
    assert_eq!(prompt.into_bytes(), expected.to_vec());
    assert_eq!(codec.calls, 1);
}
#[test]
fn wrong_bytes_binding_limits_and_authorization_fail_before_count() {
    let (session, mut source, mut codec) = fixture();
    codec.binding.tokenizer = [99; 32];
    assert!(matches!(
        session.render_current(&mut source, &mut codec, limits(), c::Activity::Idle),
        Err(c::Error::Stale)
    ));
    assert_eq!(source.reads, 0);
    codec.binding = binding();
    let tiny = Limits {
        fragment_bytes: 4,
        ..limits()
    };
    assert!(matches!(
        session.render_current(&mut source, &mut codec, tiny, c::Activity::Idle),
        Err(c::Error::Capacity)
    ));
    assert_eq!(source.reads, 0);
    source.deny = true;
    assert!(matches!(
        session.render_current(&mut source, &mut codec, limits(), c::Activity::Idle),
        Err(c::Error::Protected)
    ));
    source.deny = false;
    source.data.insert("system".into(), b"wrong".to_vec());
    assert!(matches!(
        session.render_current(&mut source, &mut codec, limits(), c::Activity::Idle),
        Err(c::Error::Stale)
    ));
    assert_eq!(codec.calls, 0);
}
#[test]
fn selection_and_undo_use_candidate_bytes_not_original_count() {
    let (mut session, mut source, mut codec) = fixture();
    let before = session
        .render_current(&mut source, &mut codec, limits(), c::Activity::Idle)
        .unwrap();
    session.record_rendered(&before, c::Activity::Idle).unwrap();
    let r = session
        .review(vec![s::Change::Exclude("history".into())], ev("exclude"))
        .unwrap();
    let preview = session.preview(r, c::Activity::Idle).unwrap();
    let rendered = session
        .render_selection(
            &preview,
            &mut source,
            &mut codec,
            limits(),
            c::Activity::Idle,
        )
        .unwrap();
    let event = session
        .commit_rendered_selection(preview, &rendered, true, c::Activity::Idle)
        .unwrap();
    assert_eq!(event.after_tokens, 12);
    assert!(event.before_tokens.unwrap() > event.after_tokens);
    assert!(matches!(
        session.record_rendered(&before, c::Activity::Idle),
        Err(c::Error::Stale)
    ));
    let undo = session.preview_undo(ev("undo"), c::Activity::Idle).unwrap();
    let restored = session
        .render_selection(&undo, &mut source, &mut codec, limits(), c::Activity::Idle)
        .unwrap();
    session
        .commit_rendered_selection(undo, &restored, true, c::Activity::Idle)
        .unwrap();
    assert_eq!(session.current().active(), &["system", "history"]);
}
#[test]
fn summary_materializes_only_summary_and_can_expand_original() {
    let (mut session, mut source, mut codec) = fixture();
    let before = session
        .render_current(&mut source, &mut codec, limits(), c::Activity::Idle)
        .unwrap();
    session.record_rendered(&before, c::Activity::Idle).unwrap();
    let mut summary = item("summary", c::Category::Summary, b"short");
    summary.sources = vec!["history".into()];
    source.data.insert("summary".into(), b"short".to_vec());
    let preview = session
        .preview_summary(summary, ev("summary"), c::Activity::Idle)
        .unwrap();
    let rendered = session
        .render_summary(
            &preview,
            &mut source,
            &mut codec,
            limits(),
            c::Activity::Idle,
        )
        .unwrap();
    assert_eq!(
        rendered.receipt().serialized_prompt,
        hash(b"BEGIN:rules|short|")
    );
    session
        .commit_rendered_summary(preview, &rendered, 1, true, c::Activity::Idle)
        .unwrap();
    let r = session
        .review(
            vec![s::Change::ExpandSummary("summary".into())],
            ev("expand"),
        )
        .unwrap();
    let preview = session.preview(r, c::Activity::Idle).unwrap();
    let expanded = session
        .render_selection(
            &preview,
            &mut source,
            &mut codec,
            limits(),
            c::Activity::Idle,
        )
        .unwrap();
    assert_eq!(
        expanded.receipt().serialized_prompt,
        before.receipt().serialized_prompt
    );
    session
        .commit_rendered_selection(preview, &expanded, true, c::Activity::Idle)
        .unwrap();
}
#[test]
fn failed_count_and_cross_session_rendered_are_not_accepted() {
    let (mut session, mut source, mut codec) = fixture();
    codec.fail = true;
    assert!(matches!(
        session.render_current(&mut source, &mut codec, limits(), c::Activity::Idle),
        Err(c::Error::UnknownCount)
    ));
    assert_eq!(session.occupancy().unwrap().measured_input, None);
    codec.fail = false;
    let (other, _, _) = fixture();
    let rendered = other
        .render_current(&mut source, &mut codec, limits(), c::Activity::Idle)
        .unwrap();
    assert!(matches!(
        session.record_rendered(&rendered, c::Activity::Idle),
        Err(c::Error::Stale)
    ));
    let rendered = session
        .render_current(&mut source, &mut codec, limits(), c::Activity::Idle)
        .unwrap();
    session
        .record_rendered(&rendered, c::Activity::Idle)
        .unwrap();
    let mut r = review(&session, &rendered);
    r.grants.swap(0, 1);
    assert!(matches!(
        session.admit_rendered_local(rendered, &r, 1, true, c::Activity::Idle),
        Err(c::Error::Protected)
    ));
}

use s::checkpoint::{Head, Record, Recovery, Store};

fn recovery(head: Head) -> Recovery {
    Recovery {
        scope: scope(),
        binding: binding(),
        budget: c::Budget {
            window: 100,
            output_reserve: 10,
            margin: 10,
        },
        workspace_revision: [4; 32],
        policy_revision: [5; 32],
        head,
    }
}
#[derive(Default)]
struct MemoryStore {
    record: Option<Record>,
}
impl Store for MemoryStore {
    fn compare_and_swap(
        &mut self,
        s: &c::Scope,
        expected: Option<Head>,
        next: &Record,
    ) -> Result<(), c::Error> {
        assert_eq!(s, &scope());
        if self.record.as_ref().map(|r| r.head) != expected {
            return Err(c::Error::Stale);
        }
        self.record = Some(Record::from_parts(next.head, next.as_bytes().to_vec()));
        Ok(())
    }
    fn load(&mut self, s: &c::Scope) -> Result<Option<Record>, c::Error> {
        assert_eq!(s, &scope());
        Ok(self
            .record
            .as_ref()
            .map(|r| Record::from_parts(r.head, r.as_bytes().to_vec())))
    }
}
#[test]
fn checkpoint_roundtrip_summary_history_and_undo_with_fresh_count() {
    let (mut session, mut source, mut codec) = fixture();
    let before = session
        .render_current(&mut source, &mut codec, limits(), c::Activity::Idle)
        .unwrap();
    session.record_rendered(&before, c::Activity::Idle).unwrap();
    let mut summary = item("summary", c::Category::Summary, b"short");
    summary.sources = vec!["history".into()];
    source.data.insert("summary".into(), b"short".to_vec());
    let p = session
        .preview_summary(summary, ev("summary-review"), c::Activity::Idle)
        .unwrap();
    let rendered = session
        .render_summary(&p, &mut source, &mut codec, limits(), c::Activity::Idle)
        .unwrap();
    session
        .commit_rendered_summary(p, &rendered, 1, true, c::Activity::Idle)
        .unwrap();
    let record = session.checkpoint(c::Activity::Idle).unwrap();
    let mut restored =
        s::Session::recover_checkpoint(&record, &recovery(record.head), c::Activity::Idle).unwrap();
    assert_ne!(session.instance(), restored.instance());
    assert_eq!(session.current(), restored.current());
    assert!(restored.item("history").is_some());
    assert_eq!(restored.history().len(), 1);
    assert_eq!(restored.occupancy().unwrap().measured_input, None);
    assert!(matches!(
        restored.record_rendered(&rendered, c::Activity::Idle),
        Err(c::Error::Stale)
    ));
    let replay = restored
        .review(
            vec![s::Change::ExpandSummary("summary".into())],
            ev("summary-review"),
        )
        .unwrap();
    assert!(matches!(
        restored.preview(replay, c::Activity::Idle),
        Err(c::Error::Stale)
    ));
    let undo = restored
        .preview_undo(ev("undo-recovered"), c::Activity::Idle)
        .unwrap();
    let restored_bytes = restored
        .render_selection(&undo, &mut source, &mut codec, limits(), c::Activity::Idle)
        .unwrap();
    restored
        .commit_rendered_selection(undo, &restored_bytes, true, c::Activity::Idle)
        .unwrap();
    assert_eq!(restored.current().active(), &["system", "history"]);
}
#[test]
fn checkpoint_rejects_modified_bytes_cross_scope_and_wrong_binding() {
    let (session, _, _) = fixture();
    let record = session.checkpoint(c::Activity::Idle).unwrap();
    let mut bytes = record.as_bytes().to_vec();
    bytes[0] ^= 1;
    let corrupted = Record::from_parts(record.head, bytes);
    assert!(matches!(
        s::Session::recover_checkpoint(&corrupted, &recovery(record.head), c::Activity::Idle),
        Err(c::Error::Stale)
    ));
    let mut expected = recovery(record.head);
    expected.scope.conversation = ConversationId::parse("another").unwrap();
    assert!(matches!(
        s::Session::recover_checkpoint(&record, &expected, c::Activity::Idle),
        Err(c::Error::Protected)
    ));
    let mut expected = recovery(record.head);
    expected.binding.tokenizer = [99; 32];
    assert!(matches!(
        s::Session::recover_checkpoint(&record, &expected, c::Activity::Idle),
        Err(c::Error::Stale)
    ));
    assert!(matches!(
        session.checkpoint(c::Activity::Tool),
        Err(c::Error::Busy)
    ));
}
#[test]
fn checkpoint_cas_refuses_old_writer_and_old_head() {
    let (mut session, mut source, mut codec) = fixture();
    let mut store = MemoryStore::default();
    let h1 = session
        .save_checkpoint(&mut store, None, c::Activity::Idle)
        .unwrap();
    let mut other =
        s::Session::load_checkpoint(&mut store, &recovery(h1), c::Activity::Idle).unwrap();
    assert_eq!(
        session.save_checkpoint(&mut store, Some(h1), c::Activity::Idle),
        Err(c::Error::Stale)
    );
    for current in [&mut session, &mut other] {
        let p = current
            .preview(
                current
                    .review(vec![s::Change::Exclude("history".into())], ev("exclude"))
                    .unwrap(),
                c::Activity::Idle,
            )
            .unwrap();
        let rendered = current
            .render_selection(&p, &mut source, &mut codec, limits(), c::Activity::Idle)
            .unwrap();
        current
            .commit_rendered_selection(p, &rendered, true, c::Activity::Idle)
            .unwrap();
    }
    let h2 = session
        .save_checkpoint(&mut store, Some(h1), c::Activity::Idle)
        .unwrap();
    assert_eq!(
        other.save_checkpoint(&mut store, Some(h1), c::Activity::Idle),
        Err(c::Error::Stale)
    );
    assert!(matches!(
        s::Session::load_checkpoint(&mut store, &recovery(h1), c::Activity::Idle),
        Err(c::Error::Stale)
    ));
    assert_eq!(
        s::Session::load_checkpoint(&mut store, &recovery(h2), c::Activity::Idle)
            .unwrap()
            .current(),
        session.current()
    );
}
#[test]
fn checkpoint_semantically_rejects_forged_active_order_even_with_new_digest() {
    let (session, _, _) = fixture();
    let record = session.checkpoint(c::Activity::Idle).unwrap();
    let mut json: serde_json::Value = serde_json::from_slice(record.as_bytes()).unwrap();
    json["active"] = serde_json::json!(["history", "system"]);
    let bytes = serde_json::to_vec(&json).unwrap();
    let head = Head {
        revision: record.head.revision,
        digest: hash(&bytes),
    };
    let forged = Record::from_parts(head, bytes);
    assert!(matches!(
        s::Session::recover_checkpoint(&forged, &recovery(head), c::Activity::Idle),
        Err(c::Error::Invalid)
    ));
}

use s::compaction::{
    Attempt, AttemptJournal, Generated, LocalGenerator, Reviewer, Settings, SummaryStore,
    Threshold, Trigger,
};
impl SummaryStore for Source {
    fn stage(&mut self, s: &c::Scope, item: &c::Item, bytes: &[u8]) -> Result<(), c::Error> {
        assert_eq!(s, &scope());
        assert_eq!(item.content, hash(bytes));
        self.data.insert(item.id.clone(), bytes.to_vec());
        Ok(())
    }
}
#[derive(Default)]
struct Journal {
    last: Option<(c::Hash, u64)>,
    attempts: usize,
}
impl AttemptJournal for Journal {
    fn reserve(&mut self, attempt: &Attempt) -> Result<(), c::Error> {
        assert_eq!(attempt.scope, scope());
        if let Some((snapshot, turn)) = self.last {
            if snapshot == attempt.snapshot
                || attempt.turn < turn
                || (attempt.trigger == Trigger::Automatic
                    && attempt.turn - turn < attempt.cooldown_turns)
            {
                return Err(c::Error::Stale);
            }
        }
        self.last = Some((attempt.snapshot, attempt.turn));
        self.attempts += 1;
        Ok(())
    }
}
struct Generator {
    output: Vec<u8>,
    calls: usize,
}
impl LocalGenerator for Generator {
    fn summarize(
        &mut self,
        s: &c::Scope,
        sources: &[Fragment],
        _: usize,
    ) -> Result<Generated, c::Error> {
        assert_eq!(s, &scope());
        assert_eq!(
            sources.iter().map(|x| x.id.as_str()).collect::<Vec<_>>(),
            vec!["history"]
        );
        self.calls += 1;
        Ok(Generated {
            bytes: self.output.clone(),
            generation_evidence: ev("generation"),
        })
    }
}
struct ReviewSummary {
    deny: bool,
}
impl Reviewer for ReviewSummary {
    fn review(
        &mut self,
        _: &c::Scope,
        _: &[Fragment],
        _: &Generated,
    ) -> Result<EvidenceId, c::Error> {
        if self.deny {
            Err(c::Error::Protected)
        } else {
            Ok(ev("semantic-review"))
        }
    }
}
fn compact_fixture() -> (s::Session, Source, Codec) {
    let (mut session, mut source, mut codec) = fixture();
    let recent = item("recent", c::Category::History, b"latest");
    let hint = s::Hint {
        id: recent.id.clone(),
        content: recent.content,
        revision: None,
        priority: s::Priority::Normal,
        last_used_turn: 2,
        dependencies: vec![],
        terms: vec![],
        may_exclude: true,
        evidence: ev("classify"),
    };
    source.data.insert("recent".into(), b"latest".to_vec());
    session.append(recent, hint, 2, c::Activity::Idle).unwrap();
    let rendered = session
        .render_current(&mut source, &mut codec, limits(), c::Activity::Idle)
        .unwrap();
    session
        .record_rendered(&rendered, c::Activity::Idle)
        .unwrap();
    (session, source, codec)
}
fn settings() -> Settings {
    Settings::local_candidate(1, 8, 128, 64)
}
const LOCAL: c::policy::Authority = c::policy::Authority::Local;
#[test]
fn compaction_threshold_uses_effective_budget_and_keeps_recent_history() {
    let (session, _, _) = compact_fixture();
    assert!(
        session
            .plan_compaction(settings(), Trigger::Automatic, LOCAL, c::Activity::Idle)
            .unwrap()
            .is_none()
    );
    let mut config = settings();
    config.threshold = Threshold::Absolute(25);
    let plan = session
        .plan_compaction(config, Trigger::Automatic, LOCAL, c::Activity::Idle)
        .unwrap()
        .unwrap();
    assert_eq!(plan.sources(), &["history"]);
    assert_eq!(plan.minimum_reduction(), 5);
    assert!(matches!(
        session.plan_compaction(
            config,
            Trigger::Manual,
            c::policy::Authority::ProviderNative,
            c::Activity::Idle
        ),
        Err(c::Error::Protected)
    ));
    assert!(matches!(
        session.plan_compaction(config, Trigger::Manual, LOCAL, c::Activity::Model),
        Err(c::Error::Busy)
    ));
}
#[test]
fn compact_generation_review_staging_and_actual_reduction() {
    let (mut session, mut source, mut codec) = compact_fixture();
    let plan = session
        .plan_compaction(settings(), Trigger::Manual, LOCAL, c::Activity::Idle)
        .unwrap()
        .unwrap();
    let mut journal = Journal::default();
    let mut generator = Generator {
        output: b"tiny".to_vec(),
        calls: 0,
    };
    let mut reviewer = ReviewSummary { deny: false };
    let prepared = session
        .prepare_compaction(
            plan,
            "sum".into(),
            &mut source,
            &mut journal,
            &mut generator,
            &mut reviewer,
            true,
            c::Activity::Idle,
        )
        .unwrap();
    assert_eq!(generator.calls, 1);
    assert_eq!(journal.attempts, 1);
    assert!(session.item("sum").is_none());
    let event = session
        .finish_compaction(
            prepared,
            &mut source,
            &mut codec,
            limits(),
            true,
            c::Activity::Idle,
        )
        .unwrap();
    assert_eq!(event.summary.as_deref(), Some("sum"));
    assert_eq!(session.current().active(), &["system", "sum", "recent"]);
    assert!(session.item("history").is_some());
}
#[test]
fn rejected_review_consumes_attempt_and_never_mutates_session() {
    let (session, mut source, _) = compact_fixture();
    let mut journal = Journal::default();
    let mut generator = Generator {
        output: b"tiny".to_vec(),
        calls: 0,
    };
    let mut reviewer = ReviewSummary { deny: true };
    for expected in [c::Error::Protected, c::Error::Stale] {
        let plan = session
            .plan_compaction(settings(), Trigger::Manual, LOCAL, c::Activity::Idle)
            .unwrap()
            .unwrap();
        assert!(
            matches!(session.prepare_compaction(plan,"sum".into(),&mut source,&mut journal,&mut generator,&mut reviewer,true,c::Activity::Idle),Err(e) if e == expected)
        );
    }
    assert_eq!(generator.calls, 1);
    assert!(!source.data.contains_key("sum"));
    assert_eq!(session.current().active(), &["system", "history", "recent"]);
}
#[test]
fn generated_summary_must_reduce_measured_prompt_and_stale_plan_is_rejected() {
    let (mut session, mut source, mut codec) = compact_fixture();
    let plan = session
        .plan_compaction(settings(), Trigger::Manual, LOCAL, c::Activity::Idle)
        .unwrap()
        .unwrap();
    let mut journal = Journal::default();
    let mut generator = Generator {
        output: b"long history".to_vec(),
        calls: 0,
    };
    let mut reviewer = ReviewSummary { deny: false };
    let prepared = session
        .prepare_compaction(
            plan,
            "sum".into(),
            &mut source,
            &mut journal,
            &mut generator,
            &mut reviewer,
            true,
            c::Activity::Idle,
        )
        .unwrap();
    assert!(matches!(
        session.finish_compaction(
            prepared,
            &mut source,
            &mut codec,
            limits(),
            true,
            c::Activity::Idle
        ),
        Err(c::Error::NoReduction)
    ));
    assert!(session.item("sum").is_none());
    let plan = session
        .plan_compaction(settings(), Trigger::Manual, LOCAL, c::Activity::Idle)
        .unwrap()
        .unwrap();
    let mut receipt = session
        .render_current(&mut source, &mut codec, limits(), c::Activity::Idle)
        .unwrap()
        .receipt()
        .clone();
    receipt.total = Observation::Measured {
        value: 30,
        evidence: ev("different-count"),
    };
    session.record_count(receipt).unwrap();
    assert!(matches!(
        session.prepare_compaction(
            plan,
            "other".into(),
            &mut source,
            &mut journal,
            &mut generator,
            &mut reviewer,
            true,
            c::Activity::Idle
        ),
        Err(c::Error::Stale)
    ));
    assert_eq!(generator.calls, 1);
}

use s::panel::{Filter, Sort};
use s::recall::Limits as RecallLimits;
fn recall_limits() -> RecallLimits {
    RecallLimits {
        document_bytes: 64,
        corpus_bytes: 256,
        documents: 10,
        hits: 10,
    }
}
fn grants(session: &s::Session, ids: &[&str]) -> Vec<s::Grant> {
    ids.iter()
        .map(|id| s::Grant {
            id: (*id).into(),
            content: session.item(id).unwrap().content,
            evidence: ev(&format!("grant-{id}")),
        })
        .collect()
}
#[test]
fn bm25_ranks_frequency_and_excludes_ungranted_documents() {
    let (mut session, mut source, _) = fixture();
    let i = item("repeat", c::Category::History, b"history history");
    let h = s::Hint {
        id: i.id.clone(),
        content: i.content,
        revision: None,
        priority: s::Priority::Normal,
        last_used_turn: 2,
        dependencies: vec![],
        terms: vec![],
        may_exclude: true,
        evidence: ev("classify"),
    };
    source
        .data
        .insert("repeat".into(), b"history history".to_vec());
    session.append(i, h, 2, c::Activity::Idle).unwrap();
    let result = session
        .search_recall(
            &scope(),
            &grants(&session, &["history", "repeat"]),
            "HISTORY",
            &mut source,
            recall_limits(),
            c::Activity::Idle,
        )
        .unwrap();
    assert_eq!(result.hits()[0].id, "repeat");
    assert_eq!(result.hits().len(), 2);
    let result = session
        .search_recall(
            &scope(),
            &grants(&session, &["history"]),
            "history",
            &mut source,
            recall_limits(),
            c::Activity::Idle,
        )
        .unwrap();
    assert_eq!(result.hits().len(), 1);
    assert_eq!(result.hits()[0].id, "history");
}
#[test]
fn recall_checks_corpus_limits_and_grants_before_reading() {
    let (session, mut source, _) = fixture();
    let mut invalid = grants(&session, &["history"]);
    invalid[0].content = [9; 32];
    assert!(matches!(
        session.search_recall(
            &scope(),
            &invalid,
            "history",
            &mut source,
            recall_limits(),
            c::Activity::Idle
        ),
        Err(c::Error::Stale)
    ));
    let limits = RecallLimits {
        document_bytes: 3,
        ..recall_limits()
    };
    assert!(matches!(
        session.search_recall(
            &scope(),
            &grants(&session, &["history"]),
            "history",
            &mut source,
            limits,
            c::Activity::Idle
        ),
        Err(c::Error::Capacity)
    ));
    assert_eq!(source.reads, 0);
    source
        .data
        .insert("history".into(), b"bad contents".to_vec());
    assert!(matches!(
        session.search_recall(
            &scope(),
            &grants(&session, &["history"]),
            "history",
            &mut source,
            recall_limits(),
            c::Activity::Idle
        ),
        Err(c::Error::Stale)
    ));
}
#[test]
fn recall_of_summarized_original_expands_then_recounts() {
    let (mut session, mut source, mut codec) = fixture();
    let before = session
        .render_current(&mut source, &mut codec, limits(), c::Activity::Idle)
        .unwrap();
    session.record_rendered(&before, c::Activity::Idle).unwrap();
    let mut summary = item("sum", c::Category::Summary, b"short");
    summary.sources = vec!["history".into()];
    source.data.insert("sum".into(), b"short".to_vec());
    let p = session
        .preview_summary(summary, ev("summary-review"), c::Activity::Idle)
        .unwrap();
    let rendered = session
        .render_summary(&p, &mut source, &mut codec, limits(), c::Activity::Idle)
        .unwrap();
    session
        .commit_rendered_summary(p, &rendered, 1, true, c::Activity::Idle)
        .unwrap();
    let allowed = grants(&session, &["history"]);
    let result = session
        .search_recall(
            &scope(),
            &allowed,
            "history",
            &mut source,
            recall_limits(),
            c::Activity::Idle,
        )
        .unwrap();
    assert_eq!(result.hits()[0].availability, s::Availability::Summarized);
    assert!(matches!(
        session.preview_recall(
            &result,
            &["history".into()],
            &[],
            ev("denied"),
            c::Activity::Idle
        ),
        Err(c::Error::Protected)
    ));
    let p = session
        .preview_recall(
            &result,
            &["history".into()],
            &allowed,
            ev("recall"),
            c::Activity::Idle,
        )
        .unwrap();
    let rendered = session
        .render_selection(&p, &mut source, &mut codec, limits(), c::Activity::Idle)
        .unwrap();
    session
        .commit_rendered_selection(p, &rendered, true, c::Activity::Idle)
        .unwrap();
    assert_eq!(session.current().active(), &["system", "history"]);
    assert!(matches!(
        session.preview_recall(
            &result,
            &["history".into()],
            &allowed,
            ev("stale"),
            c::Activity::Idle
        ),
        Err(c::Error::Stale)
    ));
}
#[test]
fn recall_restores_archived_dependencies_only_with_fresh_grants() {
    let (mut session, mut source, mut codec) = fixture();
    let dependent = item("dependent", c::Category::History, b"dependent");
    let hint = s::Hint {
        id: dependent.id.clone(),
        content: dependent.content,
        revision: None,
        priority: s::Priority::Normal,
        last_used_turn: 2,
        dependencies: vec!["history".into()],
        terms: vec![],
        may_exclude: true,
        evidence: ev("classify"),
    };
    source
        .data
        .insert("dependent".into(), b"dependent".to_vec());
    session
        .append(dependent, hint, 2, c::Activity::Idle)
        .unwrap();
    let p = session
        .preview(
            session
                .review(
                    vec![
                        s::Change::Exclude("history".into()),
                        s::Change::Exclude("dependent".into()),
                    ],
                    ev("exclude"),
                )
                .unwrap(),
            c::Activity::Idle,
        )
        .unwrap();
    let rendered = session
        .render_selection(&p, &mut source, &mut codec, limits(), c::Activity::Idle)
        .unwrap();
    session
        .commit_rendered_selection(p, &rendered, true, c::Activity::Idle)
        .unwrap();
    let one = grants(&session, &["dependent"]);
    let result = session
        .search_recall(
            &scope(),
            &one,
            "dependent",
            &mut source,
            recall_limits(),
            c::Activity::Idle,
        )
        .unwrap();
    assert!(matches!(
        session.preview_recall(
            &result,
            &["dependent".into()],
            &one,
            ev("denied"),
            c::Activity::Idle
        ),
        Err(c::Error::Protected)
    ));
    let all = grants(&session, &["dependent", "history"]);
    let p = session
        .preview_recall(
            &result,
            &["dependent".into()],
            &all,
            ev("restore"),
            c::Activity::Idle,
        )
        .unwrap();
    assert_eq!(p.snapshot().active(), &["system", "history", "dependent"]);
}
#[test]
fn panel_pages_scope_filters_and_unknown_counts() {
    let (mut session, mut source, mut codec) = fixture();
    let panel = session.panel(&scope()).unwrap();
    assert_eq!(panel.occupancy.measured_input, None);
    assert_eq!(panel.categories[&c::Category::History].active, 1);
    assert_eq!(
        session
            .panel_page(&scope(), Filter::Instructions, Sort::LedgerOrder, 10, None)
            .unwrap()
            .rows[0]
            .id,
        "system"
    );
    assert_eq!(
        session
            .panel_page(&scope(), Filter::Files, Sort::LedgerOrder, 10, None)
            .unwrap()
            .total,
        0
    );
    let first = session
        .panel_page(&scope(), Filter::All, Sort::LedgerOrder, 1, None)
        .unwrap();
    let cursor = first.next.unwrap();
    let next = session
        .panel_page(&scope(), Filter::All, Sort::LedgerOrder, 1, Some(cursor))
        .unwrap();
    assert_eq!(next.rows[0].id, "history");
    assert!(next.next.is_none());
    assert!(matches!(
        session.panel_page(
            &scope(),
            Filter::Archived,
            Sort::LedgerOrder,
            1,
            Some(cursor)
        ),
        Err(c::Error::Stale)
    ));
    let mut other = scope();
    other.conversation = ConversationId::parse("another").unwrap();
    assert!(matches!(session.panel(&other), Err(c::Error::Protected)));
    let p = session
        .preview(
            session
                .review(vec![s::Change::Exclude("history".into())], ev("exclude"))
                .unwrap(),
            c::Activity::Idle,
        )
        .unwrap();
    let rendered = session
        .render_selection(&p, &mut source, &mut codec, limits(), c::Activity::Idle)
        .unwrap();
    session
        .commit_rendered_selection(p, &rendered, true, c::Activity::Idle)
        .unwrap();
    assert!(matches!(
        session.panel_page(&scope(), Filter::All, Sort::LedgerOrder, 1, Some(cursor)),
        Err(c::Error::Stale)
    ));
    let panel = session.panel(&scope()).unwrap();
    assert_eq!(panel.categories[&c::Category::History].archived, 1);
    assert!(panel.can_undo);
}

use s::durable::{DurableSession, State};

#[derive(Default)]
struct FaultStore {
    inner: MemoryStore,
    fault: u8,
}
impl Store for FaultStore {
    fn compare_and_swap(
        &mut self,
        scope: &c::Scope,
        expected: Option<Head>,
        next: &Record,
    ) -> Result<(), c::Error> {
        if self.fault == 1 {
            return Err(c::Error::Storage);
        }
        self.inner.compare_and_swap(scope, expected, next)?;
        if self.fault == 2 {
            return Err(c::Error::Storage);
        }
        Ok(())
    }
    fn load(&mut self, scope: &c::Scope) -> Result<Option<Record>, c::Error> {
        self.inner.load(scope)
    }
}

#[test]
fn durable_selection_publishes_then_advances_and_can_recover_undo() {
    let (session, mut source, mut codec) = fixture();
    let mut store = MemoryStore::default();
    let mut durable = DurableSession::initialize(
        session,
        &mut source,
        limits(),
        &mut store,
        c::Activity::Idle,
    )
    .unwrap();
    let old = durable.acknowledged_head();
    let session = durable.session().unwrap();
    let preview = session
        .preview(
            session
                .review(
                    vec![s::Change::Exclude("history".into())],
                    ev("durable-exclude"),
                )
                .unwrap(),
            c::Activity::Idle,
        )
        .unwrap();
    let rendered = session
        .render_selection(
            &preview,
            &mut source,
            &mut codec,
            limits(),
            c::Activity::Idle,
        )
        .unwrap();
    let (head, event) = durable
        .commit_selection(preview, &rendered, true, &mut store, c::Activity::Idle)
        .unwrap();
    assert_eq!(head.revision, old.revision + 1);
    assert_eq!(
        event.after,
        durable.session().unwrap().current().fingerprint()
    );
    assert_eq!(store.load(&scope()).unwrap().unwrap().head, head);
    let restored = DurableSession::recover(&mut store, &recovery(head), c::Activity::Idle).unwrap();
    assert_eq!(restored.session().unwrap().current().active(), &["system"]);
    assert!(
        restored
            .session()
            .unwrap()
            .preview_undo(ev("durable-undo"), c::Activity::Idle)
            .is_ok()
    );
    assert_eq!(
        restored
            .session()
            .unwrap()
            .occupancy()
            .unwrap()
            .measured_input,
        None
    );
}

#[test]
fn durable_write_failure_and_lost_ack_block_until_authorized_recovery() {
    for fault in [1, 2] {
        let (session, mut source, mut codec) = fixture();
        let mut store = FaultStore::default();
        let mut durable = DurableSession::initialize(
            session,
            &mut source,
            limits(),
            &mut store,
            c::Activity::Idle,
        )
        .unwrap();
        let old = durable.acknowledged_head();
        let session = durable.session().unwrap();
        let preview = session
            .preview(
                session
                    .review(
                        vec![s::Change::Exclude("history".into())],
                        ev("durable-exclude"),
                    )
                    .unwrap(),
                c::Activity::Idle,
            )
            .unwrap();
        let rendered = session
            .render_selection(
                &preview,
                &mut source,
                &mut codec,
                limits(),
                c::Activity::Idle,
            )
            .unwrap();
        store.fault = fault;
        assert!(matches!(
            durable.commit_selection(preview, &rendered, true, &mut store, c::Activity::Idle),
            Err(c::Error::Storage)
        ));
        assert_eq!(durable.state(), State::ReconciliationRequired);
        assert_eq!(durable.acknowledged_head(), old);
        assert!(matches!(durable.session(), Err(c::Error::Busy)));
        let actual = store.load(&scope()).unwrap().unwrap().head;
        assert_eq!(actual.revision, old.revision + u64::from(fault == 2));
        if fault == 2 {
            assert!(matches!(
                DurableSession::recover(&mut store, &recovery(old), c::Activity::Idle),
                Err(c::Error::Stale)
            ));
        }
        let restored =
            DurableSession::recover(&mut store, &recovery(actual), c::Activity::Idle).unwrap();
        assert_eq!(restored.state(), State::Ready);
        assert_eq!(
            restored.session().unwrap().current().active().len(),
            if fault == 1 { 2 } else { 1 }
        );
    }
}

#[test]
fn durable_compaction_publishes_reviewed_summary_and_original_reference() {
    let (session, mut source, mut codec) = compact_fixture();
    let mut store = MemoryStore::default();
    let mut durable = DurableSession::initialize(
        session,
        &mut source,
        limits(),
        &mut store,
        c::Activity::Idle,
    )
    .unwrap();
    let mut journal = Journal::default();
    let mut generator = Generator {
        output: b"tiny".to_vec(),
        calls: 0,
    };
    let mut reviewer = ReviewSummary { deny: false };
    let session = durable.session().unwrap();
    let plan = session
        .plan_compaction(settings(), Trigger::Manual, LOCAL, c::Activity::Idle)
        .unwrap()
        .unwrap();
    let prepared = session
        .prepare_compaction(
            plan,
            "sum".into(),
            &mut source,
            &mut journal,
            &mut generator,
            &mut reviewer,
            true,
            c::Activity::Idle,
        )
        .unwrap();
    let (head, event) = durable
        .finish_compaction(
            prepared,
            &mut source,
            &mut codec,
            limits(),
            true,
            &mut store,
            c::Activity::Idle,
        )
        .unwrap();
    assert_eq!(event.summary.as_deref(), Some("sum"));
    let recovered =
        DurableSession::recover(&mut store, &recovery(head), c::Activity::Idle).unwrap();
    assert_eq!(
        recovered.session().unwrap().current().active(),
        &["system", "sum", "recent"]
    );
    assert!(recovered.session().unwrap().item("history").is_some());
    assert_eq!(journal.attempts, 1);
}

#[test]
fn durable_append_requires_content_and_failed_validation_does_not_publish() {
    let (session, mut source, _) = fixture();
    let mut store = MemoryStore::default();
    let mut durable = DurableSession::initialize(
        session,
        &mut source,
        limits(),
        &mut store,
        c::Activity::Idle,
    )
    .unwrap();
    let old = durable.acknowledged_head();
    let item = item("later", c::Category::History, b"later text");
    let hint = s::Hint {
        id: item.id.clone(),
        content: item.content,
        revision: None,
        priority: s::Priority::Normal,
        last_used_turn: 2,
        dependencies: vec![],
        terms: vec![],
        may_exclude: true,
        evidence: ev("classify"),
    };
    assert_eq!(
        durable.append(
            item.clone(),
            hint.clone(),
            2,
            &mut source,
            64,
            &mut store,
            c::Activity::Idle
        ),
        Err(c::Error::Missing)
    );
    assert_eq!(durable.state(), State::Ready);
    assert_eq!(store.load(&scope()).unwrap().unwrap().head, old);
    source.data.insert("later".into(), b"later text".to_vec());
    let head = durable
        .append(
            item,
            hint,
            2,
            &mut source,
            64,
            &mut store,
            c::Activity::Idle,
        )
        .unwrap();
    assert_eq!(head.revision, old.revision + 1);
    assert_eq!(
        durable.session().unwrap().current().active(),
        &["system", "history", "later"]
    );
}

use s::dashboard::{CapacityReport, ContextStatus, Origin, OriginRecord, PanelAccess, Provenance};
struct Catalog {
    deny: bool,
    wrong_hash: bool,
    reads: usize,
}
impl PanelAccess for Catalog {
    fn authorize_snapshot(
        &mut self,
        scope: &c::Scope,
        _: c::Hash,
        _: u64,
    ) -> Result<EvidenceId, c::Error> {
        assert_eq!(scope, &super_scope_for_dashboard());
        if self.deny {
            Err(c::Error::Protected)
        } else {
            Ok(ev("metadata-grant"))
        }
    }
    fn origin(&mut self, _: &c::Scope, item: &c::Item) -> Result<Option<OriginRecord>, c::Error> {
        self.reads += 1;
        let (detail, revision) = match item.category {
            c::Category::File => (
                Origin::File {
                    relative_label: "src/main.rs".into(),
                    lines: Some((3, 8)),
                },
                Some([4; 32]),
            ),
            c::Category::Skill => (
                Origin::Skill {
                    name: "rust-review".into(),
                    version: Some("1.0".into()),
                },
                None,
            ),
            c::Category::System => (
                Origin::Instruction {
                    label: "System rules".into(),
                },
                None,
            ),
            _ => return Ok(None),
        };
        Ok(Some(OriginRecord {
            content: if self.wrong_hash {
                [9; 32]
            } else {
                item.content
            },
            origin: item.origin.clone(),
            revision,
            detail,
        }))
    }
}
fn super_scope_for_dashboard() -> c::Scope {
    scope()
}
#[test]
fn dashboard_unknown_and_measured_context_are_not_model_window_guesses() {
    let (mut session, mut source, mut codec) = fixture();
    let mut access = Catalog {
        deny: false,
        wrong_hash: false,
        reads: 0,
    };
    let header = session
        .dashboard_header(&scope(), &mut access, None)
        .unwrap();
    assert_eq!(header.context.status, ContextStatus::Unknown);
    assert_eq!(header.context.declared_model_window, None);
    assert_eq!(header.context.reported_runtime_window, None);
    assert_eq!(header.context.occupancy_basis_points, None);
    let rendered = session
        .render_current(&mut source, &mut codec, limits(), c::Activity::Idle)
        .unwrap();
    session
        .record_rendered(&rendered, c::Activity::Idle)
        .unwrap();
    let report = CapacityReport {
        binding: binding(),
        budget: c::Budget {
            window: 100,
            output_reserve: 10,
            margin: 10,
        },
        reported_slot_tokens: 128,
        declared_model_tokens: Some(256),
        configured_cap: 100,
        runtime_evidence: ev("runtime"),
        declared_evidence: Some(ev("gguf")),
    };
    let header = session
        .dashboard_header(&scope(), &mut access, Some(&report))
        .unwrap();
    assert_eq!(header.context.status, ContextStatus::WithinBudget);
    assert_eq!(header.context.declared_model_window, Some(256));
    assert_eq!(header.context.reported_runtime_window, Some(128));
    assert_eq!(header.context.effective_input, 80);
    assert_eq!(header.context.measured_input, Some(25));
    assert_eq!(
        header.context.occupancy_basis_points.as_deref(),
        Some("3125")
    );
    let wire = serde_json::to_value(&header).unwrap();
    assert_eq!(wire["version"], 1);
    assert_eq!(wire["context"]["status"], "within_budget");
    assert_eq!(access.reads, 0);
    let stale = CapacityReport {
        binding: c::Binding {
            model: [9; 32],
            ..binding()
        },
        ..report
    };
    assert!(matches!(
        session.dashboard_header(&scope(), &mut access, Some(&stale)),
        Err(c::Error::Stale)
    ));
}
#[test]
fn dashboard_provenance_requires_exact_catalog_identity_and_scope() {
    let (mut session, _, _) = fixture();
    for (id, category, revision) in [
        ("file", c::Category::File, Some([4; 32])),
        ("skill", c::Category::Skill, None),
    ] {
        let item = item(id, category, b"private-body");
        let hint = s::Hint {
            id: id.into(),
            content: item.content,
            revision,
            priority: s::Priority::Normal,
            last_used_turn: 2,
            dependencies: vec![],
            terms: vec![],
            may_exclude: category == c::Category::File,
            evidence: ev("classify"),
        };
        session.append(item, hint, 2, c::Activity::Idle).unwrap();
    }
    let mut access = Catalog {
        deny: false,
        wrong_hash: false,
        reads: 0,
    };
    let files = session
        .dashboard_page(
            &scope(),
            &mut access,
            Filter::Files,
            Sort::LedgerOrder,
            1,
            None,
        )
        .unwrap();
    assert_eq!(files.page.total, 1);
    assert!(
        matches!(&files.page.entries[0].provenance,Provenance::File{relative_label,first_line:Some(3),last_line:Some(8),..} if relative_label=="src/main.rs")
    );
    let json = serde_json::to_string(&files.page).unwrap();
    assert!(!json.contains("private-body"));
    let instructions = session
        .dashboard_page(
            &scope(),
            &mut access,
            Filter::Instructions,
            Sort::LedgerOrder,
            1,
            None,
        )
        .unwrap();
    let cursor = instructions.next.unwrap();
    let next = session
        .dashboard_page(
            &scope(),
            &mut access,
            Filter::Instructions,
            Sort::LedgerOrder,
            1,
            Some(cursor),
        )
        .unwrap();
    assert!(
        matches!(&next.page.entries[0].provenance,Provenance::Skill{name,..} if name=="rust-review")
    );
    access.deny = true;
    let reads = access.reads;
    assert!(matches!(
        session.dashboard_page(
            &scope(),
            &mut access,
            Filter::Instructions,
            Sort::LedgerOrder,
            1,
            Some(cursor)
        ),
        Err(c::Error::Protected)
    ));
    assert_eq!(access.reads, reads);
    access.deny = false;
    access.wrong_hash = true;
    assert!(matches!(
        session.dashboard_page(
            &scope(),
            &mut access,
            Filter::Files,
            Sort::LedgerOrder,
            1,
            None
        ),
        Err(c::Error::Stale)
    ));
}

#[test]
fn full_materialization_budget_is_checked_before_first_read() {
    let (session, mut source, mut codec) = fixture();
    // Both fragments fit individually, but the complete candidate does not.
    let tight = Limits {
        fragment_bytes: 12,
        total_source_bytes: 16,
        prompt_bytes: 256,
    };
    assert!(matches!(
        session.render_current(&mut source, &mut codec, tight, c::Activity::Idle),
        Err(c::Error::Capacity)
    ));
    assert_eq!(source.reads, 0);
    assert_eq!(codec.calls, 0);
}
#[test]
fn durable_initialization_refuses_missing_or_corrupt_content() {
    for corrupt in [false, true] {
        let (session, mut source, _) = fixture();
        let mut store = MemoryStore::default();
        if corrupt {
            source
                .data
                .insert("history".into(), b"wrong bytes!".to_vec());
        } else {
            source.data.remove("history");
        }
        assert!(matches!(
            DurableSession::initialize(
                session,
                &mut source,
                limits(),
                &mut store,
                c::Activity::Idle
            ),
            Err(c::Error::Missing | c::Error::Stale)
        ));
        assert!(store.load(&scope()).unwrap().is_none());
    }
}
#[test]
fn compaction_repeated_attempt_is_denied_before_reading_sources() {
    let (session, mut source, _) = compact_fixture();
    let mut journal = Journal::default();
    let mut generator = Generator {
        output: b"tiny".to_vec(),
        calls: 0,
    };
    let mut reviewer = ReviewSummary { deny: true };
    let plan = session
        .plan_compaction(settings(), Trigger::Manual, LOCAL, c::Activity::Idle)
        .unwrap()
        .unwrap();
    assert!(matches!(
        session.prepare_compaction(
            plan,
            "sum".into(),
            &mut source,
            &mut journal,
            &mut generator,
            &mut reviewer,
            true,
            c::Activity::Idle
        ),
        Err(c::Error::Protected)
    ));
    let reads = source.reads;
    let plan = session
        .plan_compaction(settings(), Trigger::Manual, LOCAL, c::Activity::Idle)
        .unwrap()
        .unwrap();
    assert!(matches!(
        session.prepare_compaction(
            plan,
            "sum".into(),
            &mut source,
            &mut journal,
            &mut generator,
            &mut reviewer,
            true,
            c::Activity::Idle
        ),
        Err(c::Error::Stale)
    ));
    assert_eq!(source.reads, reads);
    assert_eq!(generator.calls, 1);
}

use s::dashboard::{CatalogAuthorization, CatalogOperation, OriginCatalog};
struct CatalogGuard {
    deny_read: bool,
}
impl CatalogAuthorization for CatalogGuard {
    fn snapshot(&mut self, actual: &c::Scope, _: c::Hash, _: u64) -> Result<EvidenceId, c::Error> {
        assert_eq!(actual, &scope());
        Ok(ev("catalog-snapshot"))
    }
    fn item(
        &mut self,
        actual: &c::Scope,
        _: &c::Item,
        operation: CatalogOperation,
    ) -> Result<(), c::Error> {
        assert_eq!(actual, &scope());
        if self.deny_read && operation == CatalogOperation::Read {
            Err(c::Error::Protected)
        } else {
            Ok(())
        }
    }
    fn file(
        &mut self,
        actual: &c::Scope,
        item: &c::Item,
        reference: &c::retrieval::ChunkRef,
        _: CatalogOperation,
    ) -> Result<(), c::Error> {
        assert_eq!(actual, &scope());
        assert_eq!(item.id, "file");
        assert_eq!(reference.source().label.as_str(), "src/lib.rs");
        Ok(())
    }
}
fn file_session() -> s::Session {
    let (mut session, _, _) = fixture();
    for (id, category, bytes, revision) in [
        (
            "file",
            c::Category::File,
            b"hello context\n".as_slice(),
            Some([4; 32]),
        ),
        ("skill", c::Category::Skill, b"skill body".as_slice(), None),
    ] {
        let item = item(id, category, bytes);
        let hint = s::Hint {
            id: id.into(),
            content: item.content,
            revision,
            priority: s::Priority::Normal,
            last_used_turn: 2,
            dependencies: vec![],
            terms: vec![],
            may_exclude: category == c::Category::File,
            evidence: ev("classify"),
        };
        session.append(item, hint, 2, c::Activity::Idle).unwrap();
    }
    session
}
#[test]
fn included_capture_uses_real_retrieval_origin_and_skill_metadata() {
    use c::retrieval::{Admission, Index, Label, Limits as RetrievalLimits, QueryBudget};
    let mut session = file_session();
    let mut index = Index::new(
        scope(),
        RetrievalLimits {
            source_bytes: 256,
            index_bytes: 1024,
            chunk_bytes: 64,
            chunk_lines: 1,
            sources: 8,
            chunks: 16,
        },
    )
    .unwrap();
    let file = index
        .upsert(
            &scope(),
            0,
            Label::parse("src/lib.rs").unwrap(),
            Admission::ApprovedLocalText,
            b"hello context\nsecond line\n",
        )
        .unwrap();
    let budget = QueryBudget {
        bytes: 64,
        chunks: 2,
    };
    let selection = index
        .search(
            &scope(),
            index.revision(),
            std::slice::from_ref(&file),
            "context",
            budget,
        )
        .unwrap();
    let mut catalog = OriginCatalog::new(scope(), CatalogGuard { deny_read: false });
    catalog
        .bind_file(
            &session,
            "file",
            &index,
            std::slice::from_ref(&file),
            &selection,
            0,
            budget,
        )
        .unwrap();
    let skill = session.item("skill").unwrap();
    catalog
        .bind_metadata(
            &session,
            "skill",
            OriginRecord {
                content: skill.content,
                origin: skill.origin.clone(),
                revision: None,
                detail: Origin::Skill {
                    name: "rust-review".into(),
                    version: Some("1".into()),
                },
            },
        )
        .unwrap();
    let capture = session
        .capture_included(&scope(), &mut catalog, None, 16)
        .unwrap();
    assert_eq!(capture.header.snapshot, capture.files.page.snapshot);
    assert_eq!(capture.header.snapshot, capture.instructions.page.snapshot);
    assert_eq!(capture.files.page.total, 1);
    assert!(
        matches!(&capture.files.page.entries[0].provenance,Provenance::File{relative_label,first_line:Some(1),last_line:Some(1),..} if relative_label=="src/lib.rs")
    );
    assert!(
        capture
            .instructions
            .page
            .entries
            .iter()
            .any(|e| matches!(&e.provenance,Provenance::Skill{name,..} if name=="rust-review"))
    );
    // An included-only filter must not claim an excluded file is present.
    let mut source = Source {
        data: BTreeMap::from([
            ("system".into(), b"rules".to_vec()),
            ("history".into(), b"long history".to_vec()),
            ("skill".into(), b"skill body".to_vec()),
        ]),
        reads: 0,
        deny: false,
    };
    let mut codec = Codec {
        binding: binding(),
        calls: 0,
        fail: false,
    };
    let p = session
        .preview(
            session
                .review(
                    vec![s::Change::Exclude("file".into())],
                    ev("file-exclusion"),
                )
                .unwrap(),
            c::Activity::Idle,
        )
        .unwrap();
    let rendered = session
        .render_selection(&p, &mut source, &mut codec, limits(), c::Activity::Idle)
        .unwrap();
    session
        .commit_rendered_selection(p, &rendered, true, c::Activity::Idle)
        .unwrap();
    let capture = session
        .capture_included(&scope(), &mut catalog, None, 16)
        .unwrap();
    assert_eq!(capture.files.page.total, 0);
    assert_eq!(
        session
            .dashboard_page(
                &scope(),
                &mut catalog,
                Filter::Files,
                Sort::LedgerOrder,
                16,
                None
            )
            .unwrap()
            .page
            .total,
        1
    );
}
#[test]
fn file_catalog_rejects_stale_index_wrong_fragment_and_missing_grant() {
    use c::retrieval::{Admission, Index, Label, Limits as RetrievalLimits, QueryBudget};
    let session = file_session();
    let mut index = Index::new(
        scope(),
        RetrievalLimits {
            source_bytes: 256,
            index_bytes: 1024,
            chunk_bytes: 64,
            chunk_lines: 1,
            sources: 8,
            chunks: 16,
        },
    )
    .unwrap();
    let label = Label::parse("src/lib.rs").unwrap();
    let file = index
        .upsert(
            &scope(),
            0,
            label.clone(),
            Admission::ApprovedLocalText,
            b"wrong context\n",
        )
        .unwrap();
    let budget = QueryBudget {
        bytes: 64,
        chunks: 2,
    };
    let selection = index
        .search(
            &scope(),
            index.revision(),
            std::slice::from_ref(&file),
            "context",
            budget,
        )
        .unwrap();
    let mut catalog = OriginCatalog::new(scope(), CatalogGuard { deny_read: false });
    assert_eq!(
        catalog.bind_file(&session, "file", &index, &[], &selection, 0, budget),
        Err(c::Error::Protected)
    );
    assert_eq!(
        catalog.bind_file(
            &session,
            "file",
            &index,
            std::slice::from_ref(&file),
            &selection,
            0,
            budget
        ),
        Err(c::Error::Stale)
    );
    index.remove(&scope(), index.revision(), &label).unwrap();
    assert_eq!(
        catalog.bind_file(
            &session,
            "file",
            &index,
            std::slice::from_ref(&file),
            &selection,
            0,
            budget
        ),
        Err(c::Error::Stale)
    );
}
#[test]
fn included_capture_returns_no_partial_result_after_metadata_denial() {
    let session = file_session();
    let mut catalog = OriginCatalog::new(scope(), CatalogGuard { deny_read: true });
    assert!(matches!(
        session.capture_included(&scope(), &mut catalog, None, 16),
        Err(c::Error::Protected)
    ));
    assert!(matches!(
        session.capture_included(&scope(), &mut catalog, None, 0),
        Err(c::Error::Invalid)
    ));
}

struct FileGrantGuard {
    revoked: std::rc::Rc<std::cell::Cell<bool>>,
    expected: c::Hash,
}
impl CatalogAuthorization for FileGrantGuard {
    fn snapshot(&mut self, _: &c::Scope, _: c::Hash, _: u64) -> Result<EvidenceId, c::Error> {
        Ok(ev("snapshot-grant"))
    }
    fn item(&mut self, _: &c::Scope, _: &c::Item, _: CatalogOperation) -> Result<(), c::Error> {
        Ok(())
    }
    fn file(
        &mut self,
        _: &c::Scope,
        _: &c::Item,
        reference: &c::retrieval::ChunkRef,
        _: CatalogOperation,
    ) -> Result<(), c::Error> {
        if self.revoked.get() || reference.source().hash != self.expected {
            return Err(c::Error::Protected);
        }
        Ok(())
    }
}
#[test]
fn catalog_file_grant_is_independent_and_rechecked_on_every_capture() {
    use c::retrieval::{Admission, Index, Label, Limits as RetrievalLimits, QueryBudget};
    let session = file_session();
    let mut index = Index::new(
        scope(),
        RetrievalLimits {
            source_bytes: 256,
            index_bytes: 1024,
            chunk_bytes: 64,
            chunk_lines: 1,
            sources: 8,
            chunks: 16,
        },
    )
    .unwrap();
    let a = index
        .upsert(
            &scope(),
            0,
            Label::parse("src/lib.rs").unwrap(),
            Admission::ApprovedLocalText,
            b"hello context\nother source A\n",
        )
        .unwrap();
    let b = index
        .upsert(
            &scope(),
            index.revision(),
            Label::parse("src/copy.rs").unwrap(),
            Admission::ApprovedLocalText,
            b"hello context\nother source B\n",
        )
        .unwrap();
    let budget = QueryBudget {
        bytes: 64,
        chunks: 2,
    };
    let wrong = index
        .search(
            &scope(),
            index.revision(),
            std::slice::from_ref(&b),
            "context",
            budget,
        )
        .unwrap();
    let correct = index
        .search(
            &scope(),
            index.revision(),
            std::slice::from_ref(&a),
            "context",
            budget,
        )
        .unwrap();
    let revoked = std::rc::Rc::new(std::cell::Cell::new(false));
    let mut catalog = OriginCatalog::new(
        scope(),
        FileGrantGuard {
            revoked: revoked.clone(),
            expected: a.hash,
        },
    );
    assert_eq!(
        catalog.bind_file(
            &session,
            "file",
            &index,
            std::slice::from_ref(&b),
            &wrong,
            0,
            budget
        ),
        Err(c::Error::Protected)
    );
    catalog
        .bind_file(
            &session,
            "file",
            &index,
            std::slice::from_ref(&a),
            &correct,
            0,
            budget,
        )
        .unwrap();
    assert_eq!(
        session
            .capture_included(&scope(), &mut catalog, None, 1)
            .unwrap()
            .files
            .page
            .total,
        1
    );
    revoked.set(true);
    assert!(matches!(
        session.capture_included(&scope(), &mut catalog, None, 1),
        Err(c::Error::Protected)
    ));
}
