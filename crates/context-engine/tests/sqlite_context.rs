#![cfg(feature = "sqlite-store")]
#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_context_engine::{
    self as c,
    selection::{
        self as s,
        checkpoint::Store,
        compaction::{Attempt, AttemptJournal, Trigger},
        sqlite_store::{SCHEMA_PROPOSAL, SqliteStore},
    },
};
use ai_domain::{ConversationId, OwnerId, WorkspaceId};
use sqlx::{Connection, SqliteConnection};
use tokio::runtime::Runtime;
fn scope() -> c::Scope {
    c::Scope {
        owner: OwnerId::parse("owner").unwrap(),
        workspace: WorkspaceId::parse("ws").unwrap(),
        project: None,
        conversation: ConversationId::parse("chat").unwrap(),
    }
}
fn session() -> s::Session {
    let l = c::Ledger::new(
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
        vec![],
    )
    .unwrap();
    s::Session::new(l, [4; 32], [5; 32], 1, vec![]).unwrap()
}
fn database() -> (Runtime, SqliteConnection) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut connection = runtime
        .block_on(SqliteConnection::connect("sqlite::memory:"))
        .unwrap();
    runtime
        .block_on(sqlx::raw_sql(SCHEMA_PROPOSAL).execute(&mut connection))
        .unwrap();
    (runtime, connection)
}
#[test]
fn sqlite_checkpoint_retains_history_and_rejects_stale_cas() {
    let (rt, mut conn) = database();
    let mut store = SqliteStore::new(&mut conn, &rt, scope(), true).unwrap();
    let mut session = session();
    let first = session
        .save_checkpoint(&mut store, None, c::Activity::Idle)
        .unwrap();
    session
        .update_revision([4; 32], [5; 32], 2, c::Activity::Idle)
        .unwrap();
    let second = session
        .save_checkpoint(&mut store, Some(first), c::Activity::Idle)
        .unwrap();
    assert_eq!(store.load(&scope()).unwrap().unwrap().head, second);
    assert_eq!(
        store.load_revision(&scope(), 1).unwrap().unwrap().head,
        first
    );
    session
        .update_revision([4; 32], [5; 32], 3, c::Activity::Idle)
        .unwrap();
    assert_eq!(
        session.save_checkpoint(&mut store, Some(first), c::Activity::Idle),
        Err(c::Error::Stale)
    );
    assert_eq!(
        session.save_checkpoint(&mut store, None, c::Activity::Idle),
        Err(c::Error::Stale)
    );
    let mut other = scope();
    other.conversation = ConversationId::parse("other").unwrap();
    assert!(matches!(store.load(&other), Err(c::Error::Protected)));
}
fn attempt(revision: u64, turn: u64, trigger: Trigger) -> Attempt {
    Attempt {
        scope: scope(),
        snapshot: [revision as u8; 32],
        revision,
        turn,
        trigger,
        cooldown_turns: 2,
    }
}
#[test]
fn sqlite_attempt_journal_preserves_reservations_across_adapter_recreation() {
    let (rt, mut conn) = database();
    {
        let mut store = SqliteStore::new(&mut conn, &rt, scope(), true).unwrap();
        store.reserve(&attempt(1, 1, Trigger::Automatic)).unwrap();
    }
    let mut store = SqliteStore::new(&mut conn, &rt, scope(), true).unwrap();
    assert_eq!(
        store.reserve(&attempt(1, 1, Trigger::Manual)),
        Err(c::Error::Stale)
    );
    assert_eq!(
        store.reserve(&attempt(2, 2, Trigger::Automatic)),
        Err(c::Error::Stale)
    );
    store.reserve(&attempt(2, 3, Trigger::Automatic)).unwrap();
    assert_eq!(
        store.reserve(&attempt(3, 2, Trigger::Manual)),
        Err(c::Error::Stale)
    );
    store.reserve(&attempt(3, 3, Trigger::Manual)).unwrap();
}

#[test]
fn policy_store_requires_workspace_edit_capability_and_exact_head() {
    use s::{configuration::Book, sqlite_store::SqlitePolicyStore};
    let (rt, mut conn) = database();
    let scope = scope();
    let first = Book::new(&scope, 1, vec![]).unwrap();
    let second = Book::new(&scope, 2, vec![]).unwrap();
    {
        let mut reader =
            SqlitePolicyStore::new(&mut conn, &rt, scope.clone(), true, false).unwrap();
        assert_eq!(
            reader.compare_and_swap(None, &first),
            Err(c::Error::Protected)
        );
    }
    let mut writer = SqlitePolicyStore::new(&mut conn, &rt, scope, true, true).unwrap();
    writer.compare_and_swap(None, &first).unwrap();
    assert_eq!(writer.compare_and_swap(None, &first), Err(c::Error::Stale));
    writer
        .compare_and_swap(Some(first.head()), &second)
        .unwrap();
    assert_eq!(writer.load().unwrap().unwrap().head(), second.head());
    assert_eq!(
        writer.compare_and_swap(Some(first.head()), &second),
        Err(c::Error::Stale)
    );
}
