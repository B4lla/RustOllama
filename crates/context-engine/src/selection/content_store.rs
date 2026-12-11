//! Scoped content-addressed storage of authenticated ciphertext.
//! The caller owns a private connection, workspace keys, classification,
//! item-level authorization, lease, retention and deletion. This adapter
//! does not implement a cipher or accept an unauthenticated fallback.
use super::{
    assembly::ContentSource,
    compaction::SummaryStore,
    sqlite_store::{scope_key, worker},
};
use crate::{Category, Confidentiality, Error, Hash, Item, Scope};
use sha2::{Digest, Sha256};
use sqlx::{Row, SqliteConnection};
use tokio::runtime::Runtime;

pub const MAX_PLAIN_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_SEALED_BYTES: usize = 16 * 1024 * 1024;
const INSERT: &str = include_str!("../../sql/insert_content.sql");
const SELECT: &str = "SELECT plain_bytes,sealed_bytes,sealed FROM context_content_v1
    WHERE owner=?1 AND workspace=?2 AND project=?3 AND conversation=?4 AND digest=?5
    AND plain_bytes=?6 AND sealed_bytes<=?7";

#[derive(Clone, Copy)]
pub struct Limits {
    pub max_plain_bytes: usize,
    pub max_sealed_bytes: usize,
    pub scope_sealed_bytes: u64,
    pub scope_objects: u32,
}
impl Limits {
    fn validate(self) -> Result<(), Error> {
        if self.max_plain_bytes == 0
            || self.max_plain_bytes > MAX_PLAIN_BYTES
            || self.max_sealed_bytes < self.max_plain_bytes
            || self.max_sealed_bytes > MAX_SEALED_BYTES
            || self.scope_sealed_bytes < self.max_sealed_bytes as u64
            || self.scope_sealed_bytes > i64::MAX as u64
            || self.scope_objects == 0
        {
            return Err(Error::Invalid);
        }
        Ok(())
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Operation {
    Read,
    Ingest,
    StageSummary,
}
/// The trusted host checks current scope, item classification, revocations,
/// secret exclusion and grant for each operation. A hash is never a grant.
pub trait Access {
    fn authorize(&mut self, scope: &Scope, item: &Item, operation: Operation) -> Result<(), Error>;
}
/// Host-selected authenticated encryption and key management. Implementations
/// must authenticate AAD, use unique nonces, and enforce limits before
/// allocation. No default, plaintext cipher or key serialization here.
pub trait Cipher {
    fn seal(&mut self, aad: &[u8], plain: &[u8], max_bytes: usize) -> Result<Vec<u8>, Error>;
    fn open(&mut self, aad: &[u8], sealed: &[u8], max_bytes: usize) -> Result<Vec<u8>, Error>;
}
pub struct SqliteContent<'a, A, C> {
    connection: &'a mut SqliteConnection,
    runtime: &'a Runtime,
    scope: Scope,
    limits: Limits,
    access: A,
    cipher: C,
}
fn hash(bytes: &[u8]) -> Hash {
    Sha256::digest(bytes).into()
}
fn aad(scope: &Scope, item: &Item) -> Vec<u8> {
    let mut out = b"rustollama-context-content-v1".to_vec();
    for field in scope_key(scope) {
        out.extend_from_slice(&(field.len() as u64).to_le_bytes());
        out.extend_from_slice(field.as_bytes());
    }
    out.extend_from_slice(&item.content);
    out.extend_from_slice(&item.bytes.to_le_bytes());
    out
}
impl<'a, A: Access, C: Cipher> SqliteContent<'a, A, C> {
    pub fn new(
        connection: &'a mut SqliteConnection,
        runtime: &'a Runtime,
        scope: Scope,
        limits: Limits,
        access: A,
        cipher: C,
        verified_private_connection: bool,
    ) -> Result<Self, Error> {
        worker()?;
        if !verified_private_connection {
            return Err(Error::Protected);
        }
        limits.validate()?;
        Ok(Self {
            connection,
            runtime,
            scope,
            limits,
            access,
            cipher,
        })
    }
    fn check(
        &mut self,
        scope: &Scope,
        item: &Item,
        operation: Operation,
        max: usize,
    ) -> Result<usize, Error> {
        worker()?;
        if scope != &self.scope {
            return Err(Error::Protected);
        }
        if !crate::valid_item(item) || item.content == [0; 32] {
            return Err(Error::Invalid);
        }
        let len = usize::try_from(item.bytes).map_err(|_| Error::Capacity)?;
        if len > max || len > self.limits.max_plain_bytes {
            return Err(Error::Capacity);
        }
        self.access.authorize(scope, item, operation)?;
        Ok(len)
    }
    fn load_verified(
        &mut self,
        scope: &Scope,
        item: &Item,
        len: usize,
    ) -> Result<Option<Vec<u8>>, Error> {
        let [owner, workspace, project, conversation] = scope_key(scope);
        let row = self
            .runtime
            .block_on(
                sqlx::query(SELECT)
                    .bind(owner)
                    .bind(workspace)
                    .bind(project)
                    .bind(conversation)
                    .bind(item.content.to_vec())
                    .bind(len as i64)
                    .bind(self.limits.max_sealed_bytes as i64)
                    .fetch_optional(&mut *self.connection),
            )
            .map_err(|_| Error::Storage)?;
        let Some(row) = row else {
            return Ok(None);
        };
        let stored: i64 = row.try_get("sealed_bytes").map_err(|_| Error::Storage)?;
        let sealed: Vec<u8> = row.try_get("sealed").map_err(|_| Error::Storage)?;
        if stored != sealed.len() as i64
            || sealed.is_empty()
            || sealed.len() > self.limits.max_sealed_bytes
        {
            return Err(Error::Invalid);
        }
        let plain = self.cipher.open(&aad(scope, item), &sealed, len)?;
        if plain.len() != len || hash(&plain) != item.content {
            return Err(Error::Stale);
        }
        Ok(Some(plain))
    }
    fn put(
        &mut self,
        scope: &Scope,
        item: &Item,
        bytes: &[u8],
        operation: Operation,
    ) -> Result<(), Error> {
        let len = self.check(scope, item, operation, bytes.len())?;
        if bytes.len() != len || hash(bytes) != item.content {
            return Err(Error::Stale);
        }
        if let Some(old) = self.load_verified(scope, item, len)? {
            return if old == bytes {
                Ok(())
            } else {
                Err(Error::Stale)
            };
        }
        let sealed = self
            .cipher
            .seal(&aad(scope, item), bytes, self.limits.max_sealed_bytes)?;
        // Reject accidental identity adapters; this is not proof of encryption.
        if sealed.is_empty() || sealed.len() > self.limits.max_sealed_bytes || sealed == bytes {
            return Err(Error::Protected);
        }
        let [owner, workspace, project, conversation] = scope_key(scope);
        let written = self
            .runtime
            .block_on(
                sqlx::query(INSERT)
                    .bind(owner)
                    .bind(workspace)
                    .bind(project)
                    .bind(conversation)
                    .bind(item.content.to_vec())
                    .bind(len as i64)
                    .bind(sealed.len() as i64)
                    .bind(sealed)
                    .bind(self.limits.scope_sealed_bytes as i64)
                    .bind(i64::from(self.limits.scope_objects))
                    .execute(&mut *self.connection),
            )
            .map_err(|_| Error::Storage)?;
        // Verify even a newly written value. A racing writer is acceptable
        // only if the existing object authenticates to these exact bytes.
        match self.load_verified(scope, item, len)? {
            Some(old) if old == bytes => Ok(()),
            Some(_) => Err(Error::Stale),
            None if written.rows_affected() == 0 => Err(Error::Capacity),
            None => Err(Error::Storage),
        }
    }
    /// Ingest only host-authorized immutable originals. Summary staging is
    /// separate; neither action publishes an active ledger reference.
    pub fn ingest(&mut self, scope: &Scope, item: &Item, bytes: &[u8]) -> Result<(), Error> {
        if item.category == Category::Summary {
            return Err(Error::Protected);
        }
        self.put(scope, item, bytes, Operation::Ingest)
    }
}
impl<A: Access, C: Cipher> ContentSource for SqliteContent<'_, A, C> {
    fn read(&mut self, scope: &Scope, item: &Item, max_bytes: usize) -> Result<Vec<u8>, Error> {
        let len = self.check(scope, item, Operation::Read, max_bytes)?;
        self.load_verified(scope, item, len)?.ok_or(Error::Missing)
    }
}
impl<A: Access, C: Cipher> SummaryStore for SqliteContent<'_, A, C> {
    fn stage(&mut self, scope: &Scope, item: &Item, bytes: &[u8]) -> Result<(), Error> {
        if item.category != Category::Summary || item.confidentiality != Confidentiality::LocalOnly
        {
            return Err(Error::Protected);
        }
        self.put(scope, item, bytes, Operation::StageSummary)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use ai_domain::{ConversationId, EvidenceId, Observation, OwnerId, WorkspaceId};
    use sqlx::Connection;
    struct Grant(bool);
    impl Access for Grant {
        fn authorize(&mut self, _: &Scope, _: &Item, _: Operation) -> Result<(), Error> {
            if self.0 {
                Ok(())
            } else {
                Err(Error::Protected)
            }
        }
    }
    // TEST ONLY, deliberately not encryption. Verifies adapter AAD plumbing
    // and rejects corrupted fixtures; never a production implementation.
    struct FixtureCipher;
    impl Cipher for FixtureCipher {
        fn seal(&mut self, aad: &[u8], plain: &[u8], max: usize) -> Result<Vec<u8>, Error> {
            if plain.len() + 32 > max {
                return Err(Error::Capacity);
            }
            let mut out = hash(aad).to_vec();
            out.extend(plain.iter().map(|b| b ^ 0x5a));
            Ok(out)
        }
        fn open(&mut self, aad: &[u8], sealed: &[u8], max: usize) -> Result<Vec<u8>, Error> {
            if sealed.len() < 32 || sealed[..32] != hash(aad) || sealed.len() - 32 > max {
                return Err(Error::Protected);
            }
            Ok(sealed[32..].iter().map(|b| b ^ 0x5a).collect())
        }
    }
    fn scope() -> Scope {
        Scope {
            owner: OwnerId::parse("owner").unwrap(),
            workspace: WorkspaceId::parse("workspace").unwrap(),
            project: None,
            conversation: ConversationId::parse("chat").unwrap(),
        }
    }
    fn item(id: &str, bytes: &[u8]) -> Item {
        Item {
            id: id.into(),
            category: Category::History,
            content: hash(bytes),
            origin: EvidenceId::parse("origin").unwrap(),
            bytes: bytes.len() as u64,
            pinned: false,
            critical: false,
            confidentiality: Confidentiality::LocalOnly,
            sources: vec![],
            tokens: Observation::Unknown,
        }
    }
    fn database() -> (Runtime, SqliteConnection) {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let mut conn = rt
            .block_on(SqliteConnection::connect("sqlite::memory:"))
            .unwrap();
        rt.block_on(sqlx::raw_sql(super::super::sqlite_store::SCHEMA_PROPOSAL).execute(&mut conn))
            .unwrap();
        (rt, conn)
    }
    fn limits() -> Limits {
        Limits {
            max_plain_bytes: 128,
            max_sealed_bytes: 256,
            scope_sealed_bytes: 256,
            scope_objects: 1,
        }
    }
    #[test]
    fn scoped_dedup_quota_and_live_authorization() {
        let (rt, mut conn) = database();
        let scope = scope();
        let mut store = SqliteContent::new(
            &mut conn,
            &rt,
            scope.clone(),
            limits(),
            Grant(true),
            FixtureCipher,
            true,
        )
        .unwrap();
        let a = item("first", b"hello");
        store.ingest(&scope, &a, b"hello").unwrap();
        store
            .ingest(&scope, &item("second", b"hello"), b"hello")
            .unwrap();
        assert_eq!(store.read(&scope, &a, 5).unwrap(), b"hello");
        assert_eq!(
            store.ingest(&scope, &item("third", b"other"), b"other"),
            Err(Error::Capacity)
        );
        assert_eq!(store.read(&scope, &a, 4), Err(Error::Capacity));
        let mut other = scope.clone();
        other.conversation = ConversationId::parse("other").unwrap();
        assert_eq!(store.read(&other, &a, 5), Err(Error::Protected));
        store.access.0 = false;
        assert_eq!(store.read(&scope, &a, 5), Err(Error::Protected));
    }
    #[test]
    fn staged_summary_and_corruption_are_checked() {
        let (rt, mut conn) = database();
        let scope = scope();
        let mut a = item("summary", b"hello");
        a.category = Category::Summary;
        a.sources = vec!["original".into()];
        {
            let mut store = SqliteContent::new(
                &mut conn,
                &rt,
                scope.clone(),
                limits(),
                Grant(true),
                FixtureCipher,
                true,
            )
            .unwrap();
            assert_eq!(store.ingest(&scope, &a, b"hello"), Err(Error::Protected));
            assert_eq!(store.stage(&scope, &a, b"wrong"), Err(Error::Stale));
            store.stage(&scope, &a, b"hello").unwrap();
        }
        rt.block_on(
            sqlx::query("UPDATE context_content_v1 SET sealed=zeroblob(sealed_bytes)")
                .execute(&mut conn),
        )
        .unwrap();
        let mut store = SqliteContent::new(
            &mut conn,
            &rt,
            scope.clone(),
            limits(),
            Grant(true),
            FixtureCipher,
            true,
        )
        .unwrap();
        assert_eq!(store.read(&scope, &a, 5), Err(Error::Protected));
    }
}
