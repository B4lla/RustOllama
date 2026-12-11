//! Durable local revocation/outbox for a single scope. Separate private DB,
//! never a rebuildable cache or an ACL authority. No grants are persisted.
//! Host must serialize admissions, revocations and effects under its own
//! scope fence, consult the journal on every admission/read/export and stop
//! effects on any journal error. A caller-supplied minimum revision can
//! detect a rollback to an older backup, not malicious DB modification.
use crate::retrieval::{Label, SourceRef};
use crate::{Hash, Scope, attachment_lifecycle as life};
use sha2::{Digest, Sha256};
use sqlx::{Connection, Sqlite, SqliteConnection, Transaction};

const SCHEMA: &str = include_str!("attachment_journal.sql");
const MAX_RECORDS: usize = 65536;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Denied,
    Stale,
    Capacity,
    Integrity,
    Sql,
    Pending,
    Index,
}
impl From<sqlx::Error> for Error {
    fn from(_: sqlx::Error) -> Self {
        Self::Sql
    }
}
type Result<T> = std::result::Result<T, Error>;
type Tx<'a> = Transaction<'a, Sqlite>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ticket {
    scope: Scope,
    source: SourceRef,
    sequence: u64,
}
impl Ticket {
    pub fn source(&self) -> &SourceRef {
        &self.source
    }
    pub fn sequence(&self) -> u64 {
        self.sequence
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Index,
    Context,
    CasReference,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Progress {
    pub index: Option<Hash>,
    pub context: Option<Hash>,
    pub cas_reference: Option<Hash>,
}
impl Progress {
    pub fn complete(&self) -> bool {
        self.index.is_some() && self.context.is_some() && self.cas_reference.is_some()
    }
    pub fn evidence(&self, step: Step) -> Option<Hash> {
        match step {
            Step::Index => self.index,
            Step::Context => self.context,
            Step::CasReference => self.cas_reference,
        }
    }
}
pub struct Journal {
    conn: SqliteConnection,
    scope: Scope,
    binding: Hash,
    cap: usize,
}
fn binding(scope: &Scope, cap: usize) -> Hash {
    let mut h = Sha256::new();
    h.update(b"f09-withdrawal-journal-v1");
    for id in [
        scope.owner.as_str(),
        scope.workspace.as_str(),
        scope.project.as_ref().map_or("", |p| p.as_str()),
        scope.conversation.as_str(),
    ] {
        h.update((id.len() as u64).to_le_bytes());
        h.update(id.as_bytes());
    }
    h.update((cap as u64).to_le_bytes());
    h.finalize().into()
}
fn num(n: u64) -> Result<i64> {
    i64::try_from(n).map_err(|_| Error::Capacity)
}
fn seq(n: i64) -> Result<u64> {
    u64::try_from(n).map_err(|_| Error::Integrity)
}
fn hash(bytes: Vec<u8>) -> Result<Hash> {
    let h: Hash = bytes.try_into().map_err(|_| Error::Integrity)?;
    if h == [0; 32] {
        return Err(Error::Integrity);
    }
    Ok(h)
}
fn source_valid(source: &SourceRef) -> Result<()> {
    if source.hash == [0; 32] {
        return Err(Error::Invalid);
    }
    Ok(())
}
async fn revision(tx: &mut Tx<'_>, binding: Hash) -> Result<u64> {
    let (version, stored, rev): (i64, Vec<u8>, i64) =
        sqlx::query_as("SELECT version,binding,revision FROM withdrawal_meta WHERE id=1")
            .fetch_one(&mut **tx)
            .await?;
    if version != 1 {
        return Err(Error::Integrity);
    }
    if hash(stored)? != binding {
        return Err(Error::Denied);
    }
    seq(rev)
}
async fn expect(tx: &mut Tx<'_>, binding: Hash, expected: u64) -> Result<()> {
    if revision(tx, binding).await? != expected {
        return Err(Error::Stale);
    }
    Ok(())
}
async fn bump(tx: &mut Tx<'_>, old: u64) -> Result<u64> {
    let next = old.checked_add(1).ok_or(Error::Capacity)?;
    let changed = sqlx::query("UPDATE withdrawal_meta SET revision=? WHERE id=1 AND revision=?")
        .bind(num(next)?)
        .bind(num(old)?)
        .execute(&mut **tx)
        .await?;
    if changed.rows_affected() != 1 {
        return Err(Error::Stale);
    }
    Ok(next)
}
type Row = (i64, Option<Vec<u8>>, Option<Vec<u8>>, Option<Vec<u8>>);
fn decode(row: Row) -> Result<(u64, Progress)> {
    let (n, i, c, r) = row;
    let n = seq(n)?;
    if n == 0 {
        return Err(Error::Integrity);
    }
    Ok((
        n,
        Progress {
            index: i.map(hash).transpose()?,
            context: c.map(hash).transpose()?,
            cas_reference: r.map(hash).transpose()?,
        },
    ))
}
async fn lookup(tx: &mut Tx<'_>, source: &SourceRef) -> Result<Option<(u64, Progress)>> {
    sqlx::query_as::<_, Row>(
        "SELECT sequence,index_evidence,context_evidence,cas_evidence
        FROM withdrawal WHERE label=? AND hash=?",
    )
    .bind(source.label.as_str())
    .bind(source.hash.as_slice())
    .fetch_optional(&mut **tx)
    .await?
    .map(decode)
    .transpose()
}
async fn configure(conn: &mut SqliteConnection, cap: usize) -> Result<()> {
    if !(1..=MAX_RECORDS).contains(&cap) {
        return Err(Error::Capacity);
    }
    // Require full SQLite synchronization for a file-backed host DB.
    // In-memory connections remain suitable only for tests.
    sqlx::query("PRAGMA synchronous=FULL")
        .execute(&mut *conn)
        .await?;
    let sync: i64 = sqlx::query_scalar("PRAGMA synchronous")
        .fetch_one(&mut *conn)
        .await?;
    if sync < 2 {
        return Err(Error::Integrity);
    }
    // OFF/MEMORY journaling cannot provide file-backed crash recovery.
    let mode: String = sqlx::query_scalar("PRAGMA journal_mode")
        .fetch_one(&mut *conn)
        .await?;
    if !matches!(mode.as_str(), "delete" | "truncate" | "persist" | "wal") {
        return Err(Error::Integrity);
    }
    Ok(())
}
impl Journal {
    /// Explicit new private file, never silently recreate a missing journal.
    pub async fn create(mut conn: SqliteConnection, scope: Scope, cap: usize) -> Result<Self> {
        configure(&mut conn, cap).await?;
        let b = binding(&scope, cap);
        let mut tx = conn.begin().await?;
        let count: i64 =
            sqlx::query_scalar("SELECT count(*) FROM sqlite_schema WHERE name NOT LIKE 'sqlite_%'")
                .fetch_one(&mut *tx)
                .await?;
        if count != 0 {
            return Err(Error::Invalid);
        }
        sqlx::raw_sql(SCHEMA).execute(&mut *tx).await?;
        sqlx::query("INSERT INTO withdrawal_meta(id,version,binding,revision) VALUES(1,1,?,0)")
            .bind(b.as_slice())
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(Self {
            conn,
            scope,
            binding: b,
            cap,
        })
    }
    /// Reopen existing file with the same scope/limit and external revision
    /// floor. Missing/invalid schema, old backup or wrong scope fails closed.
    pub async fn open(
        mut conn: SqliteConnection,
        scope: Scope,
        cap: usize,
        minimum_revision: u64,
    ) -> Result<Self> {
        configure(&mut conn, cap).await?;
        let b = binding(&scope, cap);
        let mut tx = conn.begin().await?;
        let rev = revision(&mut tx, b).await?;
        if rev < minimum_revision {
            return Err(Error::Stale);
        }
        let (count, max): (i64, i64) =
            sqlx::query_as("SELECT count(*),coalesce(max(sequence),0) FROM withdrawal")
                .fetch_one(&mut *tx)
                .await?;
        if seq(count)? > cap as u64 || seq(max)? > rev {
            return Err(Error::Integrity);
        }
        let result: String = sqlx::query_scalar("PRAGMA quick_check(1)")
            .fetch_one(&mut *tx)
            .await?;
        if result != "ok" {
            return Err(Error::Integrity);
        }
        tx.commit().await?;
        Ok(Self {
            conn,
            scope,
            binding: b,
            cap,
        })
    }
    fn scope(&self, scope: &Scope) -> Result<()> {
        if scope != &self.scope {
            return Err(Error::Denied);
        }
        Ok(())
    }
    fn ticket(&self, scope: &Scope, ticket: &Ticket) -> Result<()> {
        self.scope(scope)?;
        if &ticket.scope != scope {
            return Err(Error::Denied);
        }
        source_valid(&ticket.source)
    }
    pub async fn close(self) -> Result<()> {
        self.conn.close().await?;
        Ok(())
    }
    pub async fn revision(&mut self, scope: &Scope) -> Result<u64> {
        self.scope(scope)?;
        let mut tx = self.conn.begin().await?;
        let r = revision(&mut tx, self.binding).await?;
        tx.commit().await?;
        Ok(r)
    }
    /// No affirmative permission is issued here. The caller must pass a
    /// freshly authenticated host ACL decision and hold the effect fence.
    /// Full journal denies all admissions; never evict old tombstones.
    pub async fn check_source(
        &mut self,
        scope: &Scope,
        expected: u64,
        source: &SourceRef,
        approved: bool,
    ) -> Result<()> {
        self.scope(scope)?;
        source_valid(source)?;
        if !approved {
            return Err(Error::Denied);
        }
        let mut tx = self.conn.begin().await?;
        expect(&mut tx, self.binding, expected).await?;
        if lookup(&mut tx, source).await?.is_some() {
            return Err(Error::Denied);
        }
        let pending: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM withdrawal WHERE label=?
            AND (index_evidence IS NULL OR context_evidence IS NULL OR cas_evidence IS NULL)",
        )
        .bind(source.label.as_str())
        .fetch_one(&mut *tx)
        .await?;
        if pending != 0 {
            return Err(Error::Pending);
        }
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM withdrawal")
            .fetch_one(&mut *tx)
            .await?;
        if seq(count)? >= self.cap as u64 {
            return Err(Error::Capacity);
        }
        tx.commit().await?;
        Ok(())
    }
    pub async fn check_lease(
        &mut self,
        scope: &Scope,
        expected: u64,
        registry: &life::Registry,
        lease: &life::Lease,
        approved: bool,
    ) -> Result<()> {
        registry.validate(scope, lease).map_err(|_| Error::Denied)?;
        self.check_source(scope, expected, lease.source(), approved)
            .await
    }
    /// Write durable tombstone BEFORE any cleanup or further grant. No
    /// active registry restoration on restart; rehydrate only fresh ACLs
    /// filtered through check_source. Host must halt effects if commit is
    /// ambiguous, reopen/reconcile, then retry with current revision.
    pub async fn revoke(
        &mut self,
        scope: &Scope,
        expected: u64,
        source: &SourceRef,
        host_confirmed: bool,
    ) -> Result<(u64, Ticket)> {
        self.scope(scope)?;
        source_valid(source)?;
        if !host_confirmed {
            return Err(Error::Denied);
        }
        let mut tx = self.conn.begin().await?;
        expect(&mut tx, self.binding, expected).await?;
        if let Some((n, _)) = lookup(&mut tx, source).await? {
            tx.commit().await?;
            return Ok((
                expected,
                Ticket {
                    scope: scope.clone(),
                    source: source.clone(),
                    sequence: n,
                },
            ));
        }
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM withdrawal")
            .fetch_one(&mut *tx)
            .await?;
        if seq(count)? >= self.cap as u64 {
            return Err(Error::Capacity);
        }
        let next = bump(&mut tx, expected).await?;
        sqlx::query("INSERT INTO withdrawal(label,hash,sequence) VALUES(?,?,?)")
            .bind(source.label.as_str())
            .bind(source.hash.as_slice())
            .bind(num(next)?)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok((
            next,
            Ticket {
                scope: scope.clone(),
                source: source.clone(),
                sequence: next,
            },
        ))
    }
    /// Recover outstanding work without reconstructing any read grant.
    pub async fn pending(&mut self, scope: &Scope, expected: u64) -> Result<Vec<Ticket>> {
        self.scope(scope)?;
        let mut tx = self.conn.begin().await?;
        expect(&mut tx, self.binding, expected).await?;
        let rows: Vec<(String, Vec<u8>, i64)> = sqlx::query_as(
            "SELECT label,hash,sequence FROM withdrawal WHERE index_evidence IS NULL
            OR context_evidence IS NULL OR cas_evidence IS NULL ORDER BY sequence LIMIT ?",
        )
        .bind((self.cap + 1) as i64)
        .fetch_all(&mut *tx)
        .await?;
        if rows.len() > self.cap {
            return Err(Error::Integrity);
        }
        let mut tickets = Vec::with_capacity(rows.len());
        for (label, h, n) in rows {
            let n = seq(n)?;
            if n == 0 || n > expected {
                return Err(Error::Integrity);
            }
            tickets.push(Ticket {
                scope: scope.clone(),
                source: SourceRef {
                    label: Label::parse(&label).map_err(|_| Error::Integrity)?,
                    hash: hash(h)?,
                },
                sequence: n,
            });
        }
        tx.commit().await?;
        Ok(tickets)
    }
    pub async fn progress(
        &mut self,
        scope: &Scope,
        expected: u64,
        ticket: &Ticket,
    ) -> Result<Progress> {
        self.ticket(scope, ticket)?;
        let mut tx = self.conn.begin().await?;
        expect(&mut tx, self.binding, expected).await?;
        let (n, p) = lookup(&mut tx, &ticket.source).await?.ok_or(Error::Stale)?;
        if n != ticket.sequence || n > expected {
            return Err(Error::Stale);
        }
        tx.commit().await?;
        Ok(p)
    }
    /// Evidence is an attestation from the trusted host of a completed,
    /// exact idempotent cleanup effect. A different receipt cannot replace
    /// a recorded one. No physical deletion or remote erasure claim.
    pub async fn acknowledge(
        &mut self,
        scope: &Scope,
        expected: u64,
        ticket: &Ticket,
        step: Step,
        evidence: Hash,
    ) -> Result<u64> {
        self.ticket(scope, ticket)?;
        if evidence == [0; 32] {
            return Err(Error::Invalid);
        }
        let mut tx = self.conn.begin().await?;
        expect(&mut tx, self.binding, expected).await?;
        let (n, p) = lookup(&mut tx, &ticket.source).await?.ok_or(Error::Stale)?;
        if n != ticket.sequence || n > expected {
            return Err(Error::Stale);
        }
        if let Some(old) = p.evidence(step) {
            if old != evidence {
                return Err(Error::Stale);
            }
            tx.commit().await?;
            return Ok(expected);
        }
        let sql = match step {
            Step::Index => {
                "UPDATE withdrawal SET index_evidence=? WHERE label=? AND hash=? AND sequence=? AND index_evidence IS NULL"
            }
            Step::Context => {
                "UPDATE withdrawal SET context_evidence=? WHERE label=? AND hash=? AND sequence=? AND context_evidence IS NULL"
            }
            Step::CasReference => {
                "UPDATE withdrawal SET cas_evidence=? WHERE label=? AND hash=? AND sequence=? AND cas_evidence IS NULL"
            }
        };
        let changed = sqlx::query(sql)
            .bind(evidence.as_slice())
            .bind(ticket.source.label.as_str())
            .bind(ticket.source.hash.as_slice())
            .bind(num(n)?)
            .execute(&mut *tx)
            .await?;
        if changed.rows_affected() != 1 {
            return Err(Error::Stale);
        }
        let next = bump(&mut tx, expected).await?;
        tx.commit().await?;
        Ok(next)
    }
    /// Two independent transactions: the index is purged first, then the
    /// journal step is acknowledged. A crash between them leaves a pending
    /// step; exact withdraw_original is safe to retry. Host holds scope fence
    /// and reconciles index revision before retry, never auto-retries SQL.
    #[cfg(feature = "fts-lab")]
    pub async fn cleanup_index(
        &mut self,
        scope: &Scope,
        expected: u64,
        ticket: &Ticket,
        index: &mut crate::persistent_retrieval::IndexDb,
        index_revision: u64,
        evidence: Hash,
    ) -> Result<(u64, u64, usize)> {
        if evidence == [0; 32] {
            return Err(Error::Invalid);
        }
        let p = self.progress(scope, expected, ticket).await?;
        if let Some(old) = p.index {
            if old != evidence {
                return Err(Error::Stale);
            }
            let actual = index.revision(scope).await.map_err(|_| Error::Index)?;
            if actual != index_revision {
                return Err(Error::Stale);
            }
            return Ok((expected, actual, 0));
        }
        let (next, count) = index
            .withdraw_original(scope, index_revision, ticket.source())
            .await
            .map_err(|_| Error::Index)?;
        let journal_rev = self
            .acknowledge(scope, expected, ticket, Step::Index, evidence)
            .await?;
        Ok((journal_rev, next, count))
    }
}
