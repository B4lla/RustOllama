#![cfg(feature = "fts-lab")]
#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_context_engine::{self as c, persistent_retrieval as f09, retrieval as r, selection as s};
use ai_domain::{ConversationId, EvidenceId, Observation, OwnerId, WorkspaceId};
use s::dashboard::{
    CatalogAuthorization, CatalogOperation, IndexedFile, OriginCatalog, Provenance,
};
use sqlx::{Connection, SqliteConnection};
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
const TEXT: &str = "other line\nneedle α\n";
const PART: &str = "needle α\n";
fn source(label: &str, text: &str) -> f09::Reference {
    f09::Reference::direct(r::SourceRef {
        label: r::Label::parse(label).unwrap(),
        hash: r::content_hash(text.as_bytes()),
    })
}
fn grant<'a>(scope: &'a c::Scope, reference: &'a f09::Reference) -> f09::Grant<'a> {
    f09::Grant {
        scope,
        reference,
        admission: r::Admission::ApprovedLocalText,
    }
}
fn session() -> s::Session {
    let item = c::Item {
        id: "file".into(),
        category: c::Category::File,
        content: r::content_hash(PART.as_bytes()),
        origin: ev("ingest-origin"),
        bytes: PART.len() as u64,
        pinned: false,
        critical: false,
        confidentiality: c::Confidentiality::LocalOnly,
        sources: vec![],
        tokens: Observation::Unknown,
    };
    let hint = s::Hint {
        id: item.id.clone(),
        content: item.content,
        revision: Some([4; 32]),
        priority: s::Priority::Normal,
        last_used_turn: 1,
        dependencies: vec![],
        terms: vec![],
        may_exclude: true,
        evidence: ev("classify"),
    };
    s::Session::new(
        c::Ledger::new(
            scope(),
            c::Binding {
                model: [1; 32],
                tokenizer: [2; 32],
                template_and_tools: [3; 32],
            },
            c::Budget {
                window: 100,
                output_reserve: 10,
                margin: 10,
            },
            vec![item],
        )
        .unwrap(),
        [4; 32],
        [5; 32],
        1,
        vec![hint],
    )
    .unwrap()
}
struct Guard {
    revision: Rc<Cell<u64>>,
    revoked: Rc<Cell<bool>>,
    source: f09::Reference,
}
impl CatalogAuthorization for Guard {
    fn snapshot(&mut self, actual: &c::Scope, _: c::Hash, _: u64) -> Result<EvidenceId, c::Error> {
        assert_eq!(actual, &scope());
        Ok(ev("metadata"))
    }
    fn item(&mut self, _: &c::Scope, _: &c::Item, _: CatalogOperation) -> Result<(), c::Error> {
        Ok(())
    }
    fn file(
        &mut self,
        _: &c::Scope,
        _: &c::Item,
        _: &r::ChunkRef,
        _: CatalogOperation,
    ) -> Result<(), c::Error> {
        Err(c::Error::Protected)
    }
    fn indexed_file(
        &mut self,
        actual: &c::Scope,
        item: &c::Item,
        indexed: &IndexedFile,
        _: CatalogOperation,
    ) -> Result<(), c::Error> {
        assert_eq!(actual, &scope());
        assert_eq!(item.id, "file");
        if self.revoked.get() || indexed.hit().reference() != &self.source {
            return Err(c::Error::Protected);
        }
        if indexed.index_revision() != self.revision.get() {
            return Err(c::Error::Stale);
        }
        Ok(())
    }
}
#[tokio::test]
async fn persistent_index_binds_included_file_to_live_source_and_revision() {
    let scope = scope();
    let session = session();
    let mut index = f09::IndexDb::create(
        SqliteConnection::connect("sqlite::memory:").await.unwrap(),
        scope.clone(),
        r::Limits {
            source_bytes: 256,
            index_bytes: 1024,
            chunk_bytes: 64,
            chunk_lines: 1,
            sources: 8,
            chunks: 16,
        },
    )
    .await
    .unwrap();
    let source = source("src/main.rs", TEXT);
    index
        .replace(
            &grant(&scope, &source),
            0,
            None,
            TEXT,
            r::Chunking::WholeLines,
            || false,
        )
        .await
        .unwrap();
    let selection = index
        .search(
            &scope,
            1,
            &[grant(&scope, &source)],
            None,
            "needle",
            r::QueryBudget {
                bytes: 64,
                chunks: 2,
            },
            || false,
        )
        .await
        .unwrap();
    let rev = Rc::new(Cell::new(1));
    let revoked = Rc::new(Cell::new(false));
    let mut catalog = OriginCatalog::new(
        scope.clone(),
        Guard {
            revision: rev.clone(),
            revoked: revoked.clone(),
            source: source.clone(),
        },
    );
    assert_eq!(
        catalog
            .bind_indexed_file(
                &session,
                "file",
                &mut index,
                &grant(&scope, &source),
                &selection,
                0,
                "changed",
                64
            )
            .await,
        Err(c::Error::Stale)
    );
    catalog
        .bind_indexed_file(
            &session,
            "file",
            &mut index,
            &grant(&scope, &source),
            &selection,
            0,
            TEXT,
            64,
        )
        .await
        .unwrap();
    let capture = session
        .capture_included(&scope, &mut catalog, None, 16)
        .unwrap();
    assert_eq!(capture.files.page.total, 1);
    assert!(matches!(&capture.files.page.entries[0].provenance,
        Provenance::File{relative_label,first_line:Some(2),last_line:Some(2),..} if relative_label=="src/main.rs"));
    revoked.set(true);
    assert!(matches!(
        session.capture_included(&scope, &mut catalog, None, 16),
        Err(c::Error::Protected)
    ));
    revoked.set(false);
    let next = index.withdraw(&scope, 1, &[source.clone()]).await.unwrap();
    rev.set(next);
    assert!(matches!(
        session.capture_included(&scope, &mut catalog, None, 16),
        Err(c::Error::Stale)
    ));
    assert_eq!(
        catalog
            .bind_indexed_file(
                &session,
                "file",
                &mut index,
                &grant(&scope, &source),
                &selection,
                0,
                TEXT,
                64
            )
            .await,
        Err(c::Error::Stale)
    );
}
