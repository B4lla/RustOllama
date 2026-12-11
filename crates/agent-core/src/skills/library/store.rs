//! Opt-in transactional SQLite storage for one authenticated workspace.
//! Use a dedicated private database, NOT the daemon's shared schema.
//! The caller owns the connection, filesystem ACLs, backup and membership.
//! The receipt detects corruption, not malicious database rewriting.
use super::{
    Library, OwnedPackage, Result as SkillResult,
    commands::{Commands, Definition},
    snapshot::{MAX_SNAPSHOT_BYTES, Receipt},
};
use crate::skills::{Error, SkillMode};
use ai_tool_broker::Scope;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::{Row, SqlitePool};

const VERSION: i64 = 1;
const MAX_COMMAND_BYTES: usize = 512 * 1024;
const SCHEMA: &str = include_str!("store.sql");

#[derive(Debug)]
pub enum StoreError {
    Skill(Error),
    Sql(sqlx::Error),
    Conflict,
    Integrity,
    Missing,
    AlreadyExists,
}
impl From<Error> for StoreError {
    fn from(e: Error) -> Self {
        Self::Skill(e)
    }
}
impl From<sqlx::Error> for StoreError {
    fn from(e: sqlx::Error) -> Self {
        Self::Sql(e)
    }
}
type Result<T> = std::result::Result<T, StoreError>;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Version {
    generation: i64,
    digest: [u8; 32],
}
impl Version {
    pub fn generation(self) -> i64 {
        self.generation
    }
    pub fn fingerprint(self) -> [u8; 32] {
        self.digest
    }
}
pub struct State {
    version: Version,
    library: Library,
    commands: Commands,
}
impl State {
    pub fn version(&self) -> Version {
        self.version
    }
    pub fn library(&self) -> &Library {
        &self.library
    }
    pub fn commands(&self) -> &Commands {
        &self.commands
    }
}
/// Mutable state is only reachable inside a transactional update. Deletion or
/// replacement removes linked commands, even when the skill is re-imported
/// with identical bytes later in the same transaction.
pub struct Editor<'a> {
    library: &'a mut Library,
    commands: &'a mut Commands,
    membership: &'a dyn Fn(&Scope) -> bool,
}
impl Editor<'_> {
    pub fn library(&self) -> &Library {
        self.library
    }
    pub fn commands(&self) -> &Commands {
        self.commands
    }
    pub fn import(&mut self, package: &OwnedPackage, review: &str) -> SkillResult<()> {
        package.with_package(|p| self.library.import(self.library.revision(), p, review))
    }
    pub fn create(
        &mut self,
        name: &str,
        origin: &str,
        source: &str,
        review: &str,
    ) -> SkillResult<()> {
        self.library
            .create(self.library.revision(), name, origin, source, review)
    }
    pub fn edit(
        &mut self,
        previous: &str,
        package: &OwnedPackage,
        review: &str,
    ) -> SkillResult<()> {
        let before = self.library.revision();
        package.with_package(|p| self.library.edit(before, previous, p, review))?;
        if self.library.revision() != before {
            self.commands.revoke_skill(&package.name)?;
        }
        Ok(())
    }
    pub fn delete(&mut self, name: &str, review: &str) -> SkillResult<()> {
        self.library.delete(self.library.revision(), name, review)?;
        self.commands.revoke_skill(name)
    }
    pub fn assign(
        &mut self,
        scope: &Scope,
        name: &str,
        review: &str,
        mode: SkillMode,
    ) -> SkillResult<()> {
        if !(self.membership)(scope) {
            return Err(Error::Unavailable);
        }
        self.library
            .assign(self.library.revision(), scope, name, review, mode)
    }
    pub fn unassign(&mut self, scope: &Scope, name: &str, review: &str) -> SkillResult<()> {
        if !(self.membership)(scope) {
            return Err(Error::Unavailable);
        }
        self.library
            .unassign(self.library.revision(), scope, name, review)
    }
    pub fn put_command(&mut self, definition: Definition) -> SkillResult<()> {
        self.commands
            .put(self.library, self.commands.revision(), definition)
    }
    pub fn remove_command(&mut self, name: &str) -> SkillResult<()> {
        self.commands.remove(self.commands.revision(), name)
    }
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CommandData {
    revision: u64,
    definitions: Vec<Definition>,
}
fn encode_commands(commands: &Commands) -> Result<Vec<u8>> {
    let data = CommandData {
        revision: commands.revision(),
        definitions: commands.definitions().cloned().collect(),
    };
    let bytes = serde_json::to_vec(&data).map_err(|_| StoreError::Integrity)?;
    if bytes.len() > MAX_COMMAND_BYTES {
        return Err(StoreError::Integrity);
    }
    Ok(bytes)
}
fn decode_commands(scope: Scope, library: &Library, bytes: &[u8]) -> Result<Commands> {
    if bytes.len() > MAX_COMMAND_BYTES {
        return Err(StoreError::Integrity);
    }
    let data: CommandData = serde_json::from_slice(bytes).map_err(|_| StoreError::Integrity)?;
    let result = Commands::restore_definitions(scope, library, data.revision, data.definitions)?;
    if encode_commands(&result)? != bytes {
        return Err(StoreError::Integrity);
    }
    Ok(result)
}
fn field(hash: &mut Sha256, data: &[u8]) {
    hash.update((data.len() as u64).to_le_bytes());
    hash.update(data);
}
fn digest(
    scope: &Scope,
    generation: i64,
    revision: i64,
    library: &[u8],
    commands: &[u8],
) -> [u8; 32] {
    let mut hash = Sha256::new();
    field(&mut hash, b"rust-ai-skill-store-v1");
    field(&mut hash, scope.owner.as_str().as_bytes());
    field(&mut hash, scope.workspace.as_str().as_bytes());
    field(&mut hash, &generation.to_le_bytes());
    field(&mut hash, &revision.to_le_bytes());
    field(&mut hash, library);
    field(&mut hash, commands);
    hash.finalize().into()
}
fn workspace(scope: &Scope, membership: &impl Fn(&Scope) -> bool) -> Result<()> {
    if scope.project.is_some() || scope.conversation.is_some() || !membership(scope) {
        return Err(Error::Unavailable.into());
    }
    Ok(())
}
pub struct Store {
    pool: SqlitePool,
    scope: Scope,
}
impl Store {
    pub fn scope(&self) -> &Scope {
        &self.scope
    }
    pub(super) fn pool(&self) -> &SqlitePool {
        &self.pool
    }
    /// Explicit install in a dedicated database. Host configures journaling,
    /// synchronous durability and private storage before opening the pool.
    pub async fn install(
        pool: SqlitePool,
        scope: Scope,
        membership: impl Fn(&Scope) -> bool,
    ) -> Result<(Self, State)> {
        workspace(&scope, &membership)?;
        let library = Library::new(scope.clone())?;
        let commands = Commands::new(scope.clone())?;
        let snapshot = library.snapshot()?;
        let cmd = encode_commands(&commands)?;
        let digest = digest(&scope, 0, 0, snapshot.bytes(), &cmd);
        let mut tx = pool.begin().await?;
        sqlx::query(SCHEMA).execute(&mut *tx).await?;
        let n = sqlx::query("INSERT INTO skill_state (owner, workspace, format, generation, library_revision, library_hash, state_hash, library_bytes, command_bytes) VALUES (?, ?, ?, 0, 0, ?, ?, ?, ?) ON CONFLICT(owner, workspace) DO NOTHING")
            .bind(scope.owner.as_str()).bind(scope.workspace.as_str()).bind(VERSION)
            .bind(snapshot.receipt().sha256.as_slice()).bind(digest.as_slice()).bind(snapshot.bytes()).bind(cmd.as_slice())
            .execute(&mut *tx).await?.rows_affected();
        if n != 1 {
            return Err(StoreError::AlreadyExists);
        }
        tx.commit().await?;
        Ok((
            Self { pool, scope },
            State {
                version: Version {
                    generation: 0,
                    digest,
                },
                library,
                commands,
            },
        ))
    }
    /// Reopen existing storage; absence is never interpreted as an empty library.
    pub async fn open(
        pool: SqlitePool,
        scope: Scope,
        membership: impl Fn(&Scope) -> bool,
    ) -> Result<(Self, State)> {
        workspace(&scope, &membership)?;
        let store = Self { pool, scope };
        let state = store.load(&membership).await?;
        Ok((store, state))
    }
    pub async fn load(&self, membership: impl Fn(&Scope) -> bool) -> Result<State> {
        workspace(&self.scope, &membership)?;
        // Filter oversized payloads before decoding or allocating Rust buffers.
        let row = sqlx::query("SELECT format, generation, library_revision, library_hash, state_hash, CASE WHEN length(library_bytes) <= ? THEN library_bytes END AS library_bytes, CASE WHEN length(command_bytes) <= ? THEN command_bytes END AS command_bytes FROM skill_state WHERE owner = ? AND workspace = ?")
            .bind(MAX_SNAPSHOT_BYTES as i64).bind(MAX_COMMAND_BYTES as i64)
            .bind(self.scope.owner.as_str()).bind(self.scope.workspace.as_str())
            .fetch_optional(&self.pool).await?.ok_or(StoreError::Missing)?;
        let format: i64 = row.try_get("format")?;
        let generation: i64 = row.try_get("generation")?;
        let revision: i64 = row.try_get("library_revision")?;
        let lh: Vec<u8> = row.try_get("library_hash")?;
        let sh: Vec<u8> = row.try_get("state_hash")?;
        let library: Option<Vec<u8>> = row.try_get("library_bytes")?;
        let commands: Option<Vec<u8>> = row.try_get("command_bytes")?;
        let library = library.ok_or(StoreError::Integrity)?;
        let commands = commands.ok_or(StoreError::Integrity)?;
        if format != VERSION || generation < 0 || revision < 0 {
            return Err(StoreError::Integrity);
        }
        let hash: [u8; 32] = sh.try_into().map_err(|_| StoreError::Integrity)?;
        if digest(&self.scope, generation, revision, &library, &commands) != hash {
            return Err(StoreError::Integrity);
        }
        let receipt = Receipt {
            revision: revision as u64,
            sha256: lh.try_into().map_err(|_| StoreError::Integrity)?,
        };
        let library = Library::restore(self.scope.clone(), receipt, &library, &membership)?;
        let commands = decode_commands(self.scope.clone(), &library, &commands)?;
        Ok(State {
            version: Version {
                generation,
                digest: hash,
            },
            library,
            commands,
        })
    }
    /// Stage a batch in private memory; any callback error discards all changes.
    /// CAS on generation AND digest rejects concurrent or stale writers. The
    /// caller must reload after conflict or an uncertain commit result.
    pub async fn update<T>(
        &self,
        expected: Version,
        membership: impl Fn(&Scope) -> bool,
        change: impl FnOnce(&mut Editor<'_>) -> SkillResult<T>,
    ) -> Result<(State, T)> {
        let mut state = self.load(&membership).await?;
        if state.version != expected {
            return Err(StoreError::Conflict);
        }
        let result = change(&mut Editor {
            library: &mut state.library,
            commands: &mut state.commands,
            membership: &membership,
        })?;
        let snapshot = state.library.snapshot()?;
        let command_bytes = encode_commands(&state.commands)?;
        let revision =
            i64::try_from(snapshot.receipt().revision).map_err(|_| StoreError::Integrity)?;
        let generation = expected
            .generation
            .checked_add(1)
            .ok_or(StoreError::Integrity)?;
        let hash = digest(
            &self.scope,
            generation,
            revision,
            snapshot.bytes(),
            &command_bytes,
        );
        let mut tx = self.pool.begin().await?;
        let n = sqlx::query("UPDATE skill_state SET generation=?, library_revision=?, library_hash=?, state_hash=?, library_bytes=?, command_bytes=? WHERE owner=? AND workspace=? AND format=? AND generation=? AND state_hash=?")
            .bind(generation).bind(revision).bind(snapshot.receipt().sha256.as_slice()).bind(hash.as_slice())
            .bind(snapshot.bytes()).bind(command_bytes.as_slice()).bind(self.scope.owner.as_str()).bind(self.scope.workspace.as_str())
            .bind(VERSION).bind(expected.generation).bind(expected.digest.as_slice())
            .execute(&mut *tx).await?.rows_affected();
        if n != 1 {
            return Err(StoreError::Conflict);
        }
        tx.commit().await?;
        state.version = Version {
            generation,
            digest: hash,
        };
        Ok((state, result))
    }
}
