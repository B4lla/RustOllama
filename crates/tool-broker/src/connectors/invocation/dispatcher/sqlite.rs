//! SQLite journal adapter for the synchronous trusted dispatcher.
//! Call from a dedicated blocking host context, never a Tokio task.
//! No schema creation, network, OS identity, restore trust or lease here.
use super::{Intent, Journal, JournalError, Permissions, ScopedRule};
use crate::connectors::invocation::{Outcome, Output};
use crate::{Action, Decision, Scope, toolset::ToolKey};
use ai_domain::{ConversationId, EvidenceId, ProjectId, RunId};
use serde::{Deserialize, Serialize};
use sqlx::{
    ConnectOptions, SqliteConnection,
    sqlite::{SqliteConnectOptions, SqliteSynchronous},
};
use std::{path::Path, time::Duration};

pub const MIGRATION_CANDIDATE: &str = include_str!("../../../../sql/tool_dispatch_v1.sql");
type Result<T> = std::result::Result<T, JournalError>;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RuleRow {
    project: Option<String>,
    conversation: Option<String>,
    key: [String; 4],
    action: String,
    decision: String,
}
fn action(a: Action) -> &'static str {
    super::super::action(a)
}
fn parse_action(s: &str) -> Result<Action> {
    Ok(match s {
        "read" => Action::Read,
        "write" => Action::Write,
        "execute" => Action::Execute,
        "network" => Action::Network,
        "credential" => Action::Credential,
        "delete" => Action::Delete,
        "git" => Action::GitMutation,
        "install" => Action::Install,
        _ => return Err(JournalError),
    })
}
fn part(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s != "."
        && s != ".."
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
}
fn key_parts(k: &ToolKey) -> [&str; 4] {
    [&k.connector, &k.account, &k.name, &k.version]
}
fn encode_rules(p: &Permissions) -> Result<String> {
    let rows: Vec<_> = p
        .rules
        .iter()
        .map(|r| RuleRow {
            project: r.scope.project.as_ref().map(|v| v.as_str().to_owned()),
            conversation: r.scope.conversation.as_ref().map(|v| v.as_str().to_owned()),
            key: key_parts(&r.key).map(str::to_owned),
            action: action(r.action).to_owned(),
            decision: match r.decision {
                Decision::Allow => "allow",
                Decision::Ask => "ask",
                Decision::Deny => "deny",
            }
            .to_owned(),
        })
        .collect();
    let raw = serde_json::to_string(&rows).map_err(|_| JournalError)?;
    if raw.len() > 262144 {
        return Err(JournalError);
    }
    Ok(raw)
}
fn decode_rules(anchor: &Scope, revision: i64, raw: &str) -> Result<Permissions> {
    if raw.len() > 262144 {
        return Err(JournalError);
    }
    let rows: Vec<RuleRow> = serde_json::from_str(raw).map_err(|_| JournalError)?;
    let mut rules = Vec::new();
    for row in rows {
        if !row.key.iter().all(|v| part(v)) {
            return Err(JournalError);
        }
        let [connector, account, name, version] = row.key;
        let scope = Scope {
            owner: anchor.owner.clone(),
            workspace: anchor.workspace.clone(),
            project: row
                .project
                .as_deref()
                .map(ProjectId::parse)
                .transpose()
                .map_err(|_| JournalError)?,
            conversation: row
                .conversation
                .as_deref()
                .map(ConversationId::parse)
                .transpose()
                .map_err(|_| JournalError)?,
        };
        let decision = match row.decision.as_str() {
            "allow" => Decision::Allow,
            "ask" => Decision::Ask,
            "deny" => Decision::Deny,
            _ => return Err(JournalError),
        };
        rules.push(ScopedRule {
            scope,
            key: ToolKey {
                connector,
                account,
                name,
                version,
            },
            action: parse_action(&row.action)?,
            decision,
        });
    }
    let rev = u64::try_from(revision).map_err(|_| JournalError)?;
    if rev == 0 && !rules.is_empty() {
        return Err(JournalError);
    }
    let mut p = Permissions::new(anchor.clone());
    p.replace(0, rules).map_err(|_| JournalError)?;
    p.revision = rev;
    Ok(p)
}
fn project(s: &Scope) -> &str {
    s.project.as_ref().map_or("", |v| v.as_str())
}
fn chat(s: &Scope) -> Result<&str> {
    s.conversation
        .as_ref()
        .map(|v| v.as_str())
        .ok_or(JournalError)
}
fn integer(v: u64) -> Result<i64> {
    i64::try_from(v).map_err(|_| JournalError)
}
fn encode_intent(i: &Intent) -> Result<String> {
    if i.scope != i.review.request.scope
        || !key_parts(&i.key).iter().all(|v| part(v))
        || i.permission_revision == 0
        || i.review.id == 0
        || i.review.id > 128
        || i.review.turn == 0
        || i.approval_issued_ms >= i.approval_expires_ms
        || i.approval_expires_ms > i.review.deadline_ms
        || i.review.request.fingerprint == [0; 32]
        || i.target_sha256 == [0; 32]
    {
        return Err(JournalError);
    }
    let raw = serde_json::json!([
        1,
        i.scope.owner.as_str(),
        i.scope.workspace.as_str(),
        project(&i.scope),
        chat(&i.scope)?,
        i.run.as_str(),
        key_parts(&i.key),
        action(i.review.request.action),
        i.review.id,
        i.review.turn,
        i.review.deadline_ms,
        i.review.request.fingerprint,
        i.review.schema_sha256,
        i.review.arguments_sha256,
        i.target_sha256,
        i.permission_revision,
        i.approval_issued_ms,
        i.approval_expires_ms
    ])
    .to_string();
    if raw.len() > 8192 {
        return Err(JournalError);
    }
    Ok(raw)
}
fn outcome(o: Outcome) -> &'static str {
    match o {
        Outcome::Completed => "completed",
        Outcome::FailedClean => "failed_clean",
        Outcome::CancelledClean => "cancelled_clean",
        Outcome::Ambiguous => "ambiguous",
    }
}

/// Metadata for explicit offline recovery. No dispatchable args or token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recovery {
    scope: Scope,
    pub fingerprint: [u8; 32],
    pub run: RunId,
    pub call: u64,
    intent: String,
}

/// Opaque in-process keyset cursor. Bound to the exact conversation.
#[derive(Clone)]
pub struct AuditCursor {
    scope: Scope,
    before: i64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditEntry {
    pub fingerprint: [u8; 32],
    pub run: RunId,
    pub call: u64,
    pub permission_revision: u64,
    pub outcome: Option<Outcome>,
    pub evidence: Option<EvidenceId>,
    pub output_bytes: Option<usize>,
}
pub struct AuditPage {
    pub entries: Vec<AuditEntry>,
    pub next: Option<AuditCursor>,
}
const MAX_AUDIT_PAGE: usize = 64;
type AuditRow = (
    i64,
    Vec<u8>,
    String,
    i64,
    i64,
    Option<String>,
    Option<String>,
    Option<Vec<u8>>,
    Option<i64>,
);
fn audit_entry(row: &AuditRow) -> Result<AuditEntry> {
    let (_, fingerprint, run, call, revision, state, evidence, hash, bytes) = row;
    if !(1..=128).contains(call) || *revision <= 0 {
        return Err(JournalError);
    }
    let (outcome, evidence, output_bytes) = match (state, evidence, hash, bytes) {
        (None, None, None, None) => (None, None, None),
        (Some(state), Some(evidence), Some(hash), Some(bytes)) => {
            if hash.len() != 32 || !(0..=262144).contains(bytes) {
                return Err(JournalError);
            }
            let state = match state.as_str() {
                "completed" => Outcome::Completed,
                "failed_clean" => Outcome::FailedClean,
                "cancelled_clean" => Outcome::CancelledClean,
                "ambiguous" => Outcome::Ambiguous,
                _ => return Err(JournalError),
            };
            if state == Outcome::Ambiguous && (*bytes != 0 || hash.iter().any(|b| *b != 0)) {
                return Err(JournalError);
            }
            (
                Some(state),
                Some(EvidenceId::parse(evidence).map_err(|_| JournalError)?),
                Some(usize::try_from(*bytes).map_err(|_| JournalError)?),
            )
        }
        _ => return Err(JournalError),
    };
    Ok(AuditEntry {
        fingerprint: fingerprint
            .as_slice()
            .try_into()
            .map_err(|_| JournalError)?,
        run: RunId::parse(run).map_err(|_| JournalError)?,
        call: u64::try_from(*call).map_err(|_| JournalError)?,
        permission_revision: u64::try_from(*revision).map_err(|_| JournalError)?,
        outcome,
        evidence,
        output_bytes,
    })
}

pub struct SqliteJournal {
    anchor: Scope,
    options: SqliteConnectOptions,
}
impl SqliteJournal {
    pub fn open(path: &Path, scope: Scope) -> Result<Self> {
        if !path.is_absolute() || !path.is_file() {
            return Err(JournalError);
        }
        let anchor = Permissions::new(scope).anchor;
        let options = SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(false)
            .foreign_keys(true)
            .pragma("recursive_triggers", "ON")
            .synchronous(SqliteSynchronous::Full)
            .busy_timeout(Duration::from_secs(3));
        Ok(Self { anchor, options })
    }
    fn check(&self, scope: &Scope) -> Result<()> {
        if self.anchor.owner != scope.owner || self.anchor.workspace != scope.workspace {
            return Err(JournalError);
        }
        Ok(())
    }
    fn block<T>(&self, future: impl std::future::Future<Output = Result<T>>) -> Result<T> {
        if tokio::runtime::Handle::try_current().is_ok() {
            return Err(JournalError);
        }
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| JournalError)?;
        runtime.block_on(future)
    }
    async fn connect(&self) -> Result<SqliteConnection> {
        self.options.connect().await.map_err(|_| JournalError)
    }
    /// Explicit provisioning only, after migration and owner authentication.
    /// Never auto-create a missing policy during recovery or dispatch.
    pub fn provision(&mut self) -> Result<()> {
        self.block(async {
            let mut db = self.connect().await?;
            sqlx::query(
                "INSERT INTO tool_permission_v1(owner,workspace,revision,rules) VALUES(?,?,0,'[]')",
            )
            .bind(self.anchor.owner.as_str())
            .bind(self.anchor.workspace.as_str())
            .execute(&mut db)
            .await
            .map_err(|_| JournalError)?;
            Ok(())
        })
    }
    /// Metadata-only history in reverse insertion order, bounded to one chat.
    /// No raw intent, arguments, result or hash of result returned.
    /// Not a transactional snapshot across pages; terminal status may change.
    pub fn history(
        &self,
        scope: &Scope,
        cursor: Option<&AuditCursor>,
        limit: usize,
    ) -> Result<AuditPage> {
        self.check(scope)?;
        let conversation = chat(scope)?;
        if !(1..=MAX_AUDIT_PAGE).contains(&limit)
            || cursor.is_some_and(|c| &c.scope != scope || c.before <= 0)
        {
            return Err(JournalError);
        }
        let before = cursor.map(|c| c.before);
        self.block(async {
            let mut db=self.connect().await?;
            // Require explicit provisioning, never mistake missing root for an empty history.
            self.load_policy_on(&mut db,scope).await?;
            let rows: Vec<AuditRow>=sqlx::query_as(
                "SELECT sequence,fingerprint,run,call_id,revision,outcome,evidence,output_hash,output_bytes FROM tool_intent_v1 WHERE owner=? AND workspace=? AND project=? AND conversation=? AND (? IS NULL OR sequence < ?) ORDER BY sequence DESC LIMIT ?")
                .bind(scope.owner.as_str()).bind(scope.workspace.as_str()).bind(project(scope)).bind(conversation)
                .bind(before).bind(before).bind(i64::try_from(limit+1).map_err(|_|JournalError)?)
                .fetch_all(&mut db).await.map_err(|_|JournalError)?;
            let entries=rows.iter().take(limit).map(audit_entry).collect::<Result<Vec<_>>>()?;
            let next=if rows.len()>limit {
                Some(AuditCursor { scope:scope.clone(),before:rows[limit-1].0 })
            } else {None};
            Ok(AuditPage {entries,next})
        })
    }
    pub fn pending(&self, scope: &Scope) -> Result<Option<Recovery>> {
        self.check(scope)?;
        let conversation = chat(scope)?;
        self.block(async {
            let mut db = self.connect().await?;
            let row: Option<(Vec<u8>, String, i64, String)> = sqlx::query_as(
                "SELECT fingerprint,run,call_id,intent FROM tool_intent_v1 WHERE owner=? AND workspace=? AND project=? AND conversation=? AND outcome IS NULL")
                .bind(scope.owner.as_str()).bind(scope.workspace.as_str()).bind(project(scope)).bind(conversation)
                .fetch_optional(&mut db).await.map_err(|_| JournalError)?;
            row.map(|(fingerprint, run, call, intent)| {
                if intent.len() > 8192 { return Err(JournalError); }
                Ok(Recovery { scope: scope.clone(), fingerprint: fingerprint.try_into().map_err(|_| JournalError)?,
                    run: RunId::parse(&run).map_err(|_| JournalError)?, call: u64::try_from(call).map_err(|_| JournalError)?, intent })
            }).transpose()
        })
    }
    /// Only under exclusive authenticated offline recovery after proving that
    /// the original process/remote effect is resolved. No success claim or retry.
    pub fn reconcile_recovered(
        &mut self,
        item: &Recovery,
        evidence: &EvidenceId,
        confirmed: bool,
        effects_resolved: bool,
    ) -> Result<()> {
        self.check(&item.scope)?;
        if !confirmed || !effects_resolved {
            return Err(JournalError);
        }
        self.block(async {
            let mut db = self.connect().await?;
            let changed = sqlx::query("UPDATE tool_intent_v1 SET outcome='ambiguous',evidence=?,output_hash=zeroblob(32),output_bytes=0 WHERE fingerprint=? AND owner=? AND workspace=? AND project=? AND conversation=? AND run=? AND call_id=? AND intent=? AND outcome IS NULL")
                .bind(evidence.as_str()).bind(item.fingerprint.as_slice()).bind(item.scope.owner.as_str())
                .bind(item.scope.workspace.as_str()).bind(project(&item.scope)).bind(chat(&item.scope)?)
                .bind(item.run.as_str()).bind(integer(item.call)?).bind(&item.intent)
                .execute(&mut db).await.map_err(|_| JournalError)?;
            if changed.rows_affected() != 1 { return Err(JournalError); }
            Ok(())
        })
    }
}
impl Journal for SqliteJournal {
    fn load_permissions(&self, scope: &Scope) -> Result<Permissions> {
        self.check(scope)?;
        self.block(async {
            let mut db = self.connect().await?;
            let (revision, raw): (i64, String) = sqlx::query_as(
                "SELECT revision,rules FROM tool_permission_v1 WHERE owner=? AND workspace=?",
            )
            .bind(scope.owner.as_str())
            .bind(scope.workspace.as_str())
            .fetch_one(&mut db)
            .await
            .map_err(|_| JournalError)?;
            decode_rules(&self.anchor, revision, &raw)
        })
    }
    fn save_permissions(&mut self, expected: u64, next: &Permissions) -> Result<()> {
        self.check(&next.anchor)?;
        if expected.checked_add(1) != Some(next.revision) {
            return Err(JournalError);
        }
        let raw = encode_rules(next)?;
        decode_rules(&self.anchor, integer(next.revision)?, &raw)?;
        self.block(async {
            let mut db = self.connect().await?;
            let changed = sqlx::query("UPDATE tool_permission_v1 SET revision=?,rules=? WHERE owner=? AND workspace=? AND revision=?")
                .bind(integer(next.revision)?).bind(&raw).bind(self.anchor.owner.as_str())
                .bind(self.anchor.workspace.as_str()).bind(integer(expected)?).execute(&mut db).await.map_err(|_| JournalError)?;
            if changed.rows_affected() != 1 { return Err(JournalError); }
            Ok(())
        })
    }
    fn is_clear(&self, scope: &Scope) -> Result<bool> {
        self.check(scope)?;
        self.block(async {
            let mut db = self.connect().await?;
            let count: i64 = sqlx::query_scalar("SELECT count(*) FROM tool_intent_v1 WHERE owner=? AND workspace=? AND project=? AND conversation=? AND outcome IS NULL")
                .bind(scope.owner.as_str()).bind(scope.workspace.as_str()).bind(project(scope)).bind(chat(scope)?)
                .fetch_one(&mut db).await.map_err(|_| JournalError)?;
            Ok(count == 0)
        })
    }
    fn begin(&mut self, i: &Intent) -> Result<()> {
        self.check(&i.scope)?;
        let raw = encode_intent(i)?;
        self.block(async {
            let mut db = self.connect().await?;
            let current = self.load_policy_on(&mut db, &i.scope).await?;
            if current.revision != i.permission_revision || current.decide(&i.scope, &i.key, i.review.request.action) == Decision::Deny { return Err(JournalError); }
            // Single write statement compares revision and inserts under the
            // unresolved partial unique index. No check-then-write race.
            let changed = sqlx::query("INSERT INTO tool_intent_v1(fingerprint,owner,workspace,project,conversation,run,call_id,revision,intent) SELECT ?,?,?,?,?,?,?,?,? FROM tool_permission_v1 WHERE owner=? AND workspace=? AND revision=?")
                .bind(i.review.request.fingerprint.as_slice()).bind(i.scope.owner.as_str()).bind(i.scope.workspace.as_str())
                .bind(project(&i.scope)).bind(chat(&i.scope)?).bind(i.run.as_str()).bind(integer(i.review.id)?)
                .bind(integer(i.permission_revision)?).bind(&raw).bind(i.scope.owner.as_str()).bind(i.scope.workspace.as_str())
                .bind(integer(i.permission_revision)?).execute(&mut db).await.map_err(|_| JournalError)?;
            if changed.rows_affected() != 1 { return Err(JournalError); }
            Ok(())
        })
    }
    fn complete(&mut self, i: &Intent, o: &Output) -> Result<()> {
        self.check(&i.scope)?;
        if o.fingerprint != i.review.request.fingerprint
            || o.call != i.review.id
            || o.output_bytes > super::super::MAX_OUTPUT_BYTES
        {
            return Err(JournalError);
        }
        let raw = encode_intent(i)?;
        self.block(async {
            let mut db = self.connect().await?;
            let changed = sqlx::query("UPDATE tool_intent_v1 SET outcome=?,evidence=?,output_hash=?,output_bytes=? WHERE fingerprint=? AND owner=? AND workspace=? AND project=? AND conversation=? AND intent=? AND outcome IS NULL AND (?='ambiguous' OR revision=(SELECT revision FROM tool_permission_v1 WHERE owner=? AND workspace=?))")
                .bind(outcome(o.outcome)).bind(o.evidence.as_str()).bind(o.output_sha256.as_slice())
                .bind(i64::try_from(o.output_bytes).map_err(|_| JournalError)?).bind(o.fingerprint.as_slice())
                .bind(i.scope.owner.as_str()).bind(i.scope.workspace.as_str()).bind(project(&i.scope)).bind(chat(&i.scope)?)
                .bind(&raw).bind(outcome(o.outcome)).bind(i.scope.owner.as_str()).bind(i.scope.workspace.as_str())
                .execute(&mut db).await.map_err(|_| JournalError)?;
            if changed.rows_affected() != 1 { return Err(JournalError); }
            Ok(())
        })
    }
}
impl SqliteJournal {
    async fn load_policy_on(
        &self,
        db: &mut SqliteConnection,
        scope: &Scope,
    ) -> Result<Permissions> {
        let (revision, raw): (i64, String) = sqlx::query_as(
            "SELECT revision,rules FROM tool_permission_v1 WHERE owner=? AND workspace=?",
        )
        .bind(scope.owner.as_str())
        .bind(scope.workspace.as_str())
        .fetch_one(db)
        .await
        .map_err(|_| JournalError)?;
        decode_rules(&self.anchor, revision, &raw)
    }
}
