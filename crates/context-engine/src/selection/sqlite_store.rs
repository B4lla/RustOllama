//! Concrete optional SQLite adapter. The caller supplies an authorized,
//! private connection and a worker runtime. No file opening, migration,
//! credentials, retention or product schema mutation in this module.
use super::{
    checkpoint::{Head, MAX_CHECKPOINT_BYTES, Record, Store, verify_storage_record},
    compaction::{Attempt, AttemptJournal, Trigger},
};
use crate::{Error, Hash, Scope};
use sqlx::{Row, SqliteConnection, sqlite::SqliteRow};
use tokio::runtime::{Handle, Runtime};

pub const SCHEMA_PROPOSAL: &str = include_str!("../../sql/context_storage_v1.sql");
const INITIAL: &str = include_str!("../../sql/insert_initial_checkpoint.sql");
const NEXT: &str = include_str!("../../sql/insert_next_checkpoint.sql");
const RESERVE: &str = include_str!("../../sql/reserve_attempt.sql");
const LATEST: &str = "SELECT revision,digest,record FROM context_checkpoint_v1 \
    WHERE owner=?1 AND workspace=?2 AND project=?3 AND conversation=?4 ORDER BY revision DESC LIMIT 1";
const REVISION: &str = "SELECT revision,digest,record FROM context_checkpoint_v1 \
    WHERE owner=?1 AND workspace=?2 AND project=?3 AND conversation=?4 AND revision=?5";

pub struct SqliteStore<'a> {
    connection: &'a mut SqliteConnection,
    runtime: &'a Runtime,
    scope: Scope,
}
fn integer(value: u64) -> Result<i64, Error> {
    i64::try_from(value).map_err(|_| Error::Overflow)
}
pub(super) fn scope_key(scope: &Scope) -> [&str; 4] {
    [
        scope.owner.as_str(),
        scope.workspace.as_str(),
        scope.project.as_ref().map_or("", |p| p.as_str()),
        scope.conversation.as_str(),
    ]
}
pub(super) fn worker() -> Result<(), Error> {
    if Handle::try_current().is_ok() {
        Err(Error::Busy)
    } else {
        Ok(())
    }
}
fn record(row: SqliteRow, scope: &Scope) -> Result<Record, Error> {
    let revision: i64 = row.try_get("revision").map_err(|_| Error::Storage)?;
    let digest: Vec<u8> = row.try_get("digest").map_err(|_| Error::Storage)?;
    let bytes: Vec<u8> = row.try_get("record").map_err(|_| Error::Storage)?;
    if bytes.len() > MAX_CHECKPOINT_BYTES {
        return Err(Error::Capacity);
    }
    let head = Head {
        revision: u64::try_from(revision).map_err(|_| Error::Invalid)?,
        digest: Hash::try_from(digest).map_err(|_| Error::Invalid)?,
    };
    let record = Record::from_parts(head, bytes);
    verify_storage_record(&record, scope)?;
    Ok(record)
}
impl<'a> SqliteStore<'a> {
    pub fn new(
        connection: &'a mut SqliteConnection,
        runtime: &'a Runtime,
        scope: Scope,
        verified_private_connection: bool,
    ) -> Result<Self, Error> {
        worker()?;
        if !verified_private_connection {
            return Err(Error::Protected);
        }
        Ok(Self {
            connection,
            runtime,
            scope,
        })
    }
    fn check(&self, scope: &Scope) -> Result<(), Error> {
        worker()?;
        if scope != &self.scope {
            return Err(Error::Protected);
        }
        Ok(())
    }

    /// Read immutable historical metadata only. Not an authorization to
    /// reactivate an old snapshot or discard subsequent messages.
    pub fn load_revision(&mut self, scope: &Scope, revision: u64) -> Result<Option<Record>, Error> {
        self.check(scope)?;
        let [owner, workspace, project, conversation] = scope_key(scope);
        let revision = integer(revision)?;
        let row = self
            .runtime
            .block_on(
                sqlx::query(REVISION)
                    .bind(owner)
                    .bind(workspace)
                    .bind(project)
                    .bind(conversation)
                    .bind(revision)
                    .fetch_optional(&mut *self.connection),
            )
            .map_err(|_| Error::Storage)?;
        row.map(|r| record(r, scope)).transpose()
    }
}
impl Store for SqliteStore<'_> {
    fn compare_and_swap(
        &mut self,
        scope: &Scope,
        expected: Option<Head>,
        next: &Record,
    ) -> Result<(), Error> {
        self.check(scope)?;
        verify_storage_record(next, scope)?;
        let [owner, workspace, project, conversation] = scope_key(scope);
        let revision = integer(next.head.revision)?;
        let sql = if expected.is_some() { NEXT } else { INITIAL };
        let mut query = sqlx::query(sql)
            .bind(owner)
            .bind(workspace)
            .bind(project)
            .bind(conversation)
            .bind(revision)
            .bind(next.head.digest.as_slice())
            .bind(next.as_bytes());
        if let Some(head) = expected {
            if head.revision >= next.head.revision || head.digest == [0; 32] {
                return Err(Error::Stale);
            }
            query = query
                .bind(integer(head.revision)?)
                .bind(head.digest.to_vec());
        }
        let result = self
            .runtime
            .block_on(query.execute(&mut *self.connection))
            .map_err(|_| Error::Storage)?;
        if result.rows_affected() != 1 {
            return Err(Error::Stale);
        }
        Ok(())
    }
    fn load(&mut self, scope: &Scope) -> Result<Option<Record>, Error> {
        self.check(scope)?;
        let [owner, workspace, project, conversation] = scope_key(scope);
        let row = self
            .runtime
            .block_on(
                sqlx::query(LATEST)
                    .bind(owner)
                    .bind(workspace)
                    .bind(project)
                    .bind(conversation)
                    .fetch_optional(&mut *self.connection),
            )
            .map_err(|_| Error::Storage)?;
        row.map(|r| record(r, scope)).transpose()
    }
}
impl AttemptJournal for SqliteStore<'_> {
    fn reserve(&mut self, attempt: &Attempt) -> Result<(), Error> {
        self.check(&attempt.scope)?;
        if attempt.revision == 0
            || attempt.turn == 0
            || attempt.cooldown_turns == 0
            || attempt.snapshot == [0; 32]
        {
            return Err(Error::Invalid);
        }
        let [owner, workspace, project, conversation] = scope_key(&attempt.scope);
        let revision = integer(attempt.revision)?;
        let turn = integer(attempt.turn)?;
        let automatic = i64::from(attempt.trigger == Trigger::Automatic);
        let allowed_turn = integer(attempt.turn.saturating_sub(attempt.cooldown_turns))?;
        let result = self
            .runtime
            .block_on(
                sqlx::query(RESERVE)
                    .bind(owner)
                    .bind(workspace)
                    .bind(project)
                    .bind(conversation)
                    .bind(revision)
                    .bind(attempt.snapshot.as_slice())
                    .bind(turn)
                    .bind(automatic)
                    .bind(allowed_turn)
                    .execute(&mut *self.connection),
            )
            .map_err(|_| Error::Storage)?;
        if result.rows_affected() != 1 {
            return Err(Error::Stale);
        }
        Ok(())
    }
}

/// Separate workspace policy capability: a chat-scoped Store cannot write
/// settings for the entire workspace. Host verifies read/edit permission.
pub struct SqlitePolicyStore<'a> {
    connection: &'a mut SqliteConnection,
    runtime: &'a Runtime,
    scope: Scope,
    can_edit: bool,
}
impl<'a> SqlitePolicyStore<'a> {
    pub fn new(
        connection: &'a mut SqliteConnection,
        runtime: &'a Runtime,
        scope: Scope,
        verified_workspace_access: bool,
        can_edit: bool,
    ) -> Result<Self, Error> {
        worker()?;
        if !verified_workspace_access {
            return Err(Error::Protected);
        }
        Ok(Self {
            connection,
            runtime,
            scope,
            can_edit,
        })
    }
    pub fn load(&mut self) -> Result<Option<super::configuration::Book>, Error> {
        use super::configuration::{Book, Head};
        worker()?;
        let [owner, workspace, _, _] = scope_key(&self.scope);
        let row=self.runtime.block_on(sqlx::query("SELECT generation,digest,document FROM context_compaction_policy_v1 WHERE owner=?1 AND workspace=?2")
            .bind(owner).bind(workspace).fetch_optional(&mut *self.connection)).map_err(|_|Error::Storage)?;
        row.map(|r| {
            let generation: i64 = r.try_get("generation").map_err(|_| Error::Storage)?;
            let digest: Vec<u8> = r.try_get("digest").map_err(|_| Error::Storage)?;
            let bytes: Vec<u8> = r.try_get("document").map_err(|_| Error::Storage)?;
            Book::decode(
                &self.scope,
                Head {
                    generation: u64::try_from(generation).map_err(|_| Error::Invalid)?,
                    digest: Hash::try_from(digest).map_err(|_| Error::Invalid)?,
                },
                &bytes,
            )
        })
        .transpose()
    }
    /// Exact previous head and next generation; atomic single-statement CAS.
    pub fn compare_and_swap(
        &mut self,
        expected: Option<super::configuration::Head>,
        next: &super::configuration::Book,
    ) -> Result<(), Error> {
        worker()?;
        if !self.can_edit {
            return Err(Error::Protected);
        }
        next.check_scope(&self.scope)?;
        let head = next.head();
        let [owner, workspace, _, _] = scope_key(&self.scope);
        let generation = integer(head.generation)?;
        let result=if let Some(old)=expected{
            if old.generation.checked_add(1)!=Some(head.generation){return Err(Error::Stale);}
            self.runtime.block_on(sqlx::query("UPDATE context_compaction_policy_v1 SET generation=?3,digest=?4,document=?5 WHERE owner=?1 AND workspace=?2 AND generation=?6 AND digest=?7")
                .bind(owner).bind(workspace).bind(generation).bind(head.digest.to_vec()).bind(next.as_bytes())
                .bind(integer(old.generation)?).bind(old.digest.to_vec()).execute(&mut *self.connection))
        }else{
            if head.generation!=1{return Err(Error::Stale);}
            self.runtime.block_on(sqlx::query("INSERT INTO context_compaction_policy_v1(owner,workspace,generation,digest,document) VALUES (?1,?2,?3,?4,?5) ON CONFLICT DO NOTHING")
                .bind(owner).bind(workspace).bind(generation).bind(head.digest.to_vec()).bind(next.as_bytes()).execute(&mut *self.connection))
        }.map_err(|_|Error::Storage)?;
        if result.rows_affected() != 1 {
            return Err(Error::Stale);
        }
        Ok(())
    }
}
