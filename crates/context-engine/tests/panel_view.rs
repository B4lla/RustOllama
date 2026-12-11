#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_context_engine::{self as c, selection as s};
use ai_domain::{ConversationId, EvidenceId, Observation, OwnerId, WorkspaceId};
use s::{
    dashboard::{IncludedCapture, Origin, OriginRecord, PageResult, PanelAccess, Provenance},
    panel::Cursor,
    panel_view::{List, PAGE_SIZE, PanelModel, PanelSource, SessionSource},
};
use sha2::{Digest, Sha256};
use std::{cell::Cell, rc::Rc};
fn ev(id: &str) -> EvidenceId {
    EvidenceId::parse(id).unwrap()
}
fn scope() -> c::Scope {
    c::Scope {
        owner: OwnerId::parse("owner").unwrap(),
        workspace: WorkspaceId::parse("ws").unwrap(),
        project: None,
        conversation: ConversationId::parse("chat").unwrap(),
    }
}
fn session(n: usize, revision: c::Hash) -> s::Session {
    let mut specs = vec![
        ("system".to_owned(), c::Category::System),
        ("skill".to_owned(), c::Category::Skill),
    ];
    for i in 0..n {
        specs.push((format!("file-{i:03}"), c::Category::File));
    }
    let items = specs
        .into_iter()
        .map(|(id, category)| c::Item {
            content: Sha256::digest(id.as_bytes()).into(),
            bytes: id.len() as u64,
            id,
            category,
            origin: ev("origin"),
            pinned: false,
            critical: false,
            confidentiality: c::Confidentiality::LocalOnly,
            sources: vec![],
            tokens: Observation::Unknown,
        })
        .collect::<Vec<_>>();
    let hints = items
        .iter()
        .map(|i| s::Hint {
            id: i.id.clone(),
            content: i.content,
            revision: (i.category == c::Category::File).then_some(revision),
            priority: s::Priority::Normal,
            last_used_turn: 1,
            dependencies: vec![],
            terms: vec![],
            may_exclude: i.category == c::Category::File,
            evidence: ev("classify"),
        })
        .collect();
    s::Session::new(
        c::Ledger::new(
            scope(),
            c::Binding {
                model: [1; 32],
                tokenizer: [2; 32],
                template_and_tools: [3; 32],
            },
            c::Budget {
                window: 1000,
                output_reserve: 100,
                margin: 20,
            },
            items,
        )
        .unwrap(),
        revision,
        [5; 32],
        1,
        hints,
    )
    .unwrap()
}
struct Access {
    deny: Rc<Cell<bool>>,
    revision: c::Hash,
}
impl PanelAccess for Access {
    fn authorize_snapshot(
        &mut self,
        actual: &c::Scope,
        _: c::Hash,
        _: u64,
    ) -> Result<EvidenceId, c::Error> {
        if self.deny.get() || actual != &scope() {
            return Err(c::Error::Protected);
        }
        Ok(ev("metadata"))
    }
    fn origin(
        &mut self,
        actual: &c::Scope,
        item: &c::Item,
    ) -> Result<Option<OriginRecord>, c::Error> {
        if self.deny.get() || actual != &scope() {
            return Err(c::Error::Protected);
        }
        let (detail, revision) = match item.category {
            c::Category::File => (
                Origin::File {
                    relative_label: format!("src/{}.rs", item.id),
                    lines: Some((2, 3)),
                },
                Some(self.revision),
            ),
            c::Category::Skill => (
                Origin::Skill {
                    name: "review".into(),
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
            content: item.content,
            origin: item.origin.clone(),
            revision,
            detail,
        }))
    }
}
fn source(n: usize) -> (SessionSource<Access>, Rc<Cell<bool>>) {
    let deny = Rc::new(Cell::new(false));
    (
        SessionSource::new(
            session(n, [4; 32]),
            scope(),
            Access {
                deny: deny.clone(),
                revision: [4; 32],
            },
            None,
        ),
        deny,
    )
}
#[test]
fn actual_dashboard_pages_and_unknown_state_are_preserved() {
    let (mut source, _) = source(PAGE_SIZE + 3);
    let mut model = PanelModel::default();
    assert!(model.header().is_none());
    assert!(!model.has_next(List::Files));
    model.refresh(&mut source).unwrap();
    let h = model.header().unwrap();
    assert_eq!(h.context.measured_input, None);
    assert_eq!(h.context.occupancy_basis_points, None);
    assert_eq!(h.context.session_window, 1000);
    assert_eq!(h.context.effective_input, 880);
    assert_eq!(h.context.reported_runtime_window, None);
    assert_eq!(
        model.range(List::Files),
        Some((1, PAGE_SIZE, PAGE_SIZE + 3))
    );
    assert!(
        matches!(&model.page(List::Files).unwrap().entries[0].provenance,
        Provenance::File{relative_label,first_line:Some(2),last_line:Some(3),..} if relative_label=="src/file-000.rs")
    );
    assert_eq!(model.range(List::Instructions), Some((1, 2, 2)));
    assert!(
        model
            .page(List::Instructions)
            .unwrap()
            .entries
            .iter()
            .any(|e| matches!(&e.provenance,
        Provenance::Skill{name,version:Some(v)} if name=="review"&&v=="1.0"))
    );
    assert!(model.move_page(&mut source, List::Files, true).unwrap());
    assert_eq!(
        model.range(List::Files),
        Some((PAGE_SIZE + 1, PAGE_SIZE + 3, PAGE_SIZE + 3))
    );
    assert!(!model.move_page(&mut source, List::Files, true).unwrap());
    assert!(model.move_page(&mut source, List::Files, false).unwrap());
    assert_eq!(
        model.range(List::Files),
        Some((1, PAGE_SIZE, PAGE_SIZE + 3))
    );
    assert!(!model.has_previous(List::Files));
}
#[test]
fn revoked_grants_and_session_replacement_clear_all_metadata() {
    let (mut source, deny) = source(PAGE_SIZE + 1);
    let mut model = PanelModel::default();
    model.refresh(&mut source).unwrap();
    deny.set(true);
    assert_eq!(
        model.move_page(&mut source, List::Files, true),
        Err(c::Error::Protected)
    );
    assert!(model.header().is_none());
    assert!(model.page(List::Instructions).is_none());
    assert_eq!(model.error(), Some(c::Error::Protected));
    deny.set(false);
    model.refresh(&mut source).unwrap();
    source.replace_session(session(PAGE_SIZE + 2, [4; 32]), None);
    assert_eq!(
        model.move_page(&mut source, List::Files, true),
        Err(c::Error::Stale)
    );
    assert!(model.header().is_none());
    model.refresh(&mut source).unwrap();
    model.invalidate();
    assert!(model.header().is_none());
    assert!(model.error().is_none());
}
struct InvalidCapture {
    inner: SessionSource<Access>,
}
impl PanelSource for InvalidCapture {
    fn capture(&mut self, limit: usize) -> Result<IncludedCapture, c::Error> {
        let mut capture = self.inner.capture(limit)?;
        capture.files.page.snapshot = [0; 32];
        Ok(capture)
    }
    fn page(
        &mut self,
        snapshot: c::Hash,
        revision: u64,
        list: List,
        cursor: Option<Cursor>,
        limit: usize,
    ) -> Result<PageResult, c::Error> {
        self.inner.page(snapshot, revision, list, cursor, limit)
    }
}
#[test]
fn inconsistent_capture_never_displays_partial_lists() {
    let (inner, _) = source(1);
    let mut source = InvalidCapture { inner };
    let mut model = PanelModel::default();
    assert_eq!(model.refresh(&mut source), Err(c::Error::Stale));
    assert!(model.header().is_none());
    assert!(model.page(List::Files).is_none());
    assert!(model.page(List::Instructions).is_none());
}

use s::{
    assembly::{ContentSource, Fragment, Limits, PromptCodec},
    checkpoint::{Head, Record, Store},
    durable::DurableSession,
    panel_view::DurableSource,
};
use std::cell::RefCell;
#[derive(Default)]
struct FixtureStore {
    record: Option<Record>,
    fail: bool,
}
impl Store for FixtureStore {
    fn compare_and_swap(
        &mut self,
        actual: &c::Scope,
        expected: Option<Head>,
        next: &Record,
    ) -> Result<(), c::Error> {
        assert_eq!(actual, &scope());
        if self.fail {
            return Err(c::Error::Storage);
        }
        if self.record.as_ref().map(|r| r.head) != expected {
            return Err(c::Error::Stale);
        }
        self.record = Some(Record::from_parts(next.head, next.as_bytes().to_vec()));
        Ok(())
    }
    fn load(&mut self, actual: &c::Scope) -> Result<Option<Record>, c::Error> {
        assert_eq!(actual, &scope());
        Ok(self
            .record
            .as_ref()
            .map(|r| Record::from_parts(r.head, r.as_bytes().to_vec())))
    }
}
struct FixtureContent;
impl ContentSource for FixtureContent {
    fn read(&mut self, actual: &c::Scope, item: &c::Item, max: usize) -> Result<Vec<u8>, c::Error> {
        assert_eq!(actual, &scope());
        if item.id.len() > max {
            return Err(c::Error::Capacity);
        }
        Ok(item.id.as_bytes().to_vec())
    }
}
struct FixtureCodec;
impl PromptCodec for FixtureCodec {
    fn binding(&self) -> c::Binding {
        c::Binding {
            model: [1; 32],
            tokenizer: [2; 32],
            template_and_tools: [3; 32],
        }
    }
    fn render(&mut self, parts: &[Fragment], max: usize) -> Result<Vec<u8>, c::Error> {
        let mut bytes = Vec::new();
        for part in parts {
            bytes.extend_from_slice(&part.bytes);
            bytes.push(b'\n');
        }
        if bytes.len() > max {
            return Err(c::Error::Capacity);
        }
        Ok(bytes)
    }
    fn count(&mut self, bytes: &[u8]) -> Result<(u64, EvidenceId), c::Error> {
        // Test codec counts bytes, not a production tokenizer.
        Ok((bytes.len() as u64, ev("fixture-count")))
    }
}
fn panel_limits() -> Limits {
    Limits {
        fragment_bytes: 64,
        total_source_bytes: 4096,
        prompt_bytes: 4096,
    }
}
#[test]
fn durable_workbench_projection_tracks_live_receipts_and_publication() {
    let mut store = FixtureStore::default();
    let durable = DurableSession::initialize(
        session(PAGE_SIZE + 1, [4; 32]),
        &mut FixtureContent,
        panel_limits(),
        &mut store,
        c::Activity::Idle,
    )
    .unwrap();
    let host = Rc::new(RefCell::new(durable));
    let capacity = Rc::new(RefCell::new(None));
    let mut source = DurableSource::new(
        host.clone(),
        scope(),
        Access {
            deny: Rc::new(Cell::new(false)),
            revision: [4; 32],
        },
        capacity.clone(),
    );
    let mut model = PanelModel::default();
    model.refresh(&mut source).unwrap();
    let snapshot = model.header().unwrap().snapshot;
    assert_eq!(model.header().unwrap().context.measured_input, None);
    {
        let mut host = host.borrow_mut();
        let rendered = host
            .session()
            .unwrap()
            .render_current(
                &mut FixtureContent,
                &mut FixtureCodec,
                panel_limits(),
                c::Activity::Idle,
            )
            .unwrap();
        host.record_rendered(&rendered, c::Activity::Idle).unwrap();
        assert_eq!(host.session().unwrap().current().fingerprint(), snapshot);
    }
    assert_eq!(
        model.move_page(&mut source, List::Files, true),
        Err(c::Error::Stale)
    );
    assert!(model.header().is_none());
    model.refresh(&mut source).unwrap();
    assert!(model.header().unwrap().context.measured_input.is_some());

    *capacity.borrow_mut() = Some(s::dashboard::CapacityReport {
        binding: c::Binding {
            model: [1; 32],
            tokenizer: [2; 32],
            template_and_tools: [3; 32],
        },
        budget: c::Budget {
            window: 1000,
            output_reserve: 100,
            margin: 20,
        },
        reported_slot_tokens: 2048,
        declared_model_tokens: None,
        configured_cap: 1000,
        runtime_evidence: ev("fixture-runtime"),
        declared_evidence: None,
    });
    assert_eq!(
        model.move_page(&mut source, List::Files, true),
        Err(c::Error::Stale)
    );
    assert!(model.header().is_none());
    model.refresh(&mut source).unwrap();
    assert_eq!(model.header().unwrap().snapshot, snapshot);
    assert_eq!(
        model.header().unwrap().context.reported_runtime_window,
        Some(2048)
    );
    assert!(model.move_page(&mut source, List::Files, true).unwrap());
    // Withdraw the capacity report while on a later page. Even returning
    // to the first page must discard the outdated report.
    *capacity.borrow_mut() = None;
    assert_eq!(
        model.move_page(&mut source, List::Files, false),
        Err(c::Error::Stale)
    );
    assert!(model.header().is_none());
    model.refresh(&mut source).unwrap();
    assert_eq!(
        model.header().unwrap().context.reported_runtime_window,
        None
    );
    {
        let mut host = host.borrow_mut();
        let session = host.session().unwrap();
        let preview = session
            .preview(
                session
                    .review(
                        vec![s::Change::Exclude("file-000".into())],
                        ev("remove-file"),
                    )
                    .unwrap(),
                c::Activity::Idle,
            )
            .unwrap();
        let rendered = session
            .render_selection(
                &preview,
                &mut FixtureContent,
                &mut FixtureCodec,
                panel_limits(),
                c::Activity::Idle,
            )
            .unwrap();
        host.commit_selection(preview, &rendered, true, &mut store, c::Activity::Idle)
            .unwrap();
    }
    assert_eq!(
        model.move_page(&mut source, List::Files, true),
        Err(c::Error::Stale)
    );
    assert!(model.header().is_none());
    model.refresh(&mut source).unwrap();
    assert_eq!(model.range(List::Files), Some((1, PAGE_SIZE, PAGE_SIZE)));
    assert_ne!(model.page(List::Files).unwrap().entries[0].id, "file-000");
    {
        let mut host = host.borrow_mut();
        let session = host.session().unwrap();
        let preview = session
            .preview(
                session
                    .review(
                        vec![s::Change::Exclude("file-001".into())],
                        ev("remove-second"),
                    )
                    .unwrap(),
                c::Activity::Idle,
            )
            .unwrap();
        let rendered = session
            .render_selection(
                &preview,
                &mut FixtureContent,
                &mut FixtureCodec,
                panel_limits(),
                c::Activity::Idle,
            )
            .unwrap();
        store.fail = true;
        assert!(matches!(
            host.commit_selection(preview, &rendered, true, &mut store, c::Activity::Idle),
            Err(c::Error::Storage)
        ));
    }
    assert_eq!(model.refresh(&mut source), Err(c::Error::Busy));
    assert!(model.page(List::Files).is_none());
}
#[test]
fn replacement_with_identical_snapshot_does_not_reuse_previous_cursor() {
    let (mut source, _) = source(PAGE_SIZE + 1);
    let mut model = PanelModel::default();
    model.refresh(&mut source).unwrap();
    assert!(model.move_page(&mut source, List::Files, true).unwrap());
    // First page has no cursor; instance must still be checked.
    source.replace_session(session(PAGE_SIZE + 1, [4; 32]), None);
    assert_eq!(
        model.move_page(&mut source, List::Files, false),
        Err(c::Error::Stale)
    );
    assert!(model.header().is_none());
}

#[test]
fn workbench_switch_discards_previous_chat_and_denied_source() {
    use s::panel_view::WorkbenchSource;
    let (a, _) = source(PAGE_SIZE + 3);
    let (b, deny) = source(2);
    let mut slot = WorkbenchSource::default();
    let mut model = PanelModel::default();
    model
        .switch_source(&mut slot, WorkbenchSource::attached(a))
        .unwrap();
    model.move_page(&mut slot, List::Files, true).unwrap();
    assert!(model.has_previous(List::Files));
    deny.set(true);
    assert_eq!(
        model.switch_source(&mut slot, WorkbenchSource::attached(b)),
        Err(c::Error::Protected)
    );
    assert!(model.header().is_none());
    assert!(model.page(List::Files).is_none());
    assert!(!model.has_previous(List::Files));
    let (c, _) = source(2);
    model
        .switch_source(&mut slot, WorkbenchSource::attached(c))
        .unwrap();
    assert_eq!(model.range(List::Files), Some((1, 2, 2)));
    model
        .switch_source(&mut slot, WorkbenchSource::default())
        .unwrap();
    assert!(!slot.is_attached());
    assert!(model.header().is_none());
    assert_eq!(model.refresh(&mut slot), Err(c::Error::Missing));
}
#[test]
fn occupancy_and_model_limits_distinguish_measured_unknown_and_over_budget() {
    use s::dashboard::{CapacityReport, ContextStatus};
    use s::panel_view::presentation::{Language, number, title};
    let mut model = PanelModel::default();
    let deny = Rc::new(Cell::new(false));
    let make = |count: Option<u64>| {
        let mut session = session(1, [4; 32]);
        if let Some(value) = count {
            session
                .record_count(c::Receipt {
                    snapshot: session.current().fingerprint(),
                    serialized_prompt: [7; 32],
                    total: Observation::Measured {
                        value,
                        evidence: ev("fixture-tokenizer"),
                    },
                })
                .unwrap();
        }
        let report = CapacityReport {
            binding: c::Binding {
                model: [1; 32],
                tokenizer: [2; 32],
                template_and_tools: [3; 32],
            },
            budget: c::Budget {
                window: 1000,
                output_reserve: 100,
                margin: 20,
            },
            reported_slot_tokens: 2048,
            declared_model_tokens: Some(4096),
            configured_cap: 1000,
            runtime_evidence: ev("fixture-runtime"),
            declared_evidence: Some(ev("fixture-gguf")),
        };
        SessionSource::new(
            session,
            scope(),
            Access {
                deny: deny.clone(),
                revision: [4; 32],
            },
            Some(report),
        )
    };
    for (count, status, basis, available, excess) in [
        (None, ContextStatus::Unknown, None, None, None),
        (
            Some(440),
            ContextStatus::WithinBudget,
            Some("5000"),
            Some(440),
            None,
        ),
        (
            Some(1100),
            ContextStatus::OverBudget,
            Some("12500"),
            None,
            Some(220),
        ),
    ] {
        model.refresh(&mut make(count)).unwrap();
        let h = model.header().unwrap();
        assert_eq!(h.context.status, status);
        assert_eq!(h.context.occupancy_basis_points.as_deref(), basis);
        assert_eq!(h.context.available_input, available);
        assert_eq!(h.context.excess_input, excess);
        assert_eq!(h.context.declared_model_window, Some(4096));
        assert_eq!(h.context.reported_runtime_window, Some(2048));
        assert_eq!(h.context.configured_cap, Some(1000));
        assert_eq!(h.context.effective_input, 880);
        let files = model.page(List::Files).unwrap();
        assert_eq!(
            title(&files.entries[0], Language::Spanish),
            "src/file-000.rs:2–3"
        );
        let instructions = model.page(List::Instructions).unwrap();
        assert!(
            instructions
                .entries
                .iter()
                .any(|e| title(e, Language::English) == "review · 1.0")
        );
    }
    assert_eq!(number(None, Language::Spanish), "Desconocido");
}
