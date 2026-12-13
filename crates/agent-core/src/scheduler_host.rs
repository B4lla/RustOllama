//! Explicit local F16 lab. No product DB, provider or authenticated IPC.
//! Use disposable private directories and cooperating writers.
#[path = "bin/scheduler_probe/controlled_setup.rs"]
mod controlled_setup;
#[cfg(any(windows, target_os = "linux"))]
#[path = "bin/scheduler_probe/desktop_notice.rs"]
mod desktop_notice;
#[path = "bin/scheduler_probe/fence_evidence.rs"]
mod fence_evidence;
#[path = "bin/scheduler_probe/history_audit.rs"]
mod history_audit;
#[cfg(target_os = "linux")]
#[path = "bin/scheduler_probe/linux_fence.rs"]
mod linux_fence;
#[cfg(target_os = "linux")]
#[path = "bin/scheduler_probe/linux_notice.rs"]
mod linux_notice;
#[path = "bin/scheduler_probe/local_approval.rs"]
mod local_approval;
#[path = "bin/scheduler_probe/local_dispatch.rs"]
mod local_dispatch;
#[path = "bin/scheduler_probe/local_recovery.rs"]
mod local_recovery;
#[path = "bin/scheduler_probe/sealed_result.rs"]
mod sealed_result;
#[path = "bin/scheduler_probe/service_control.rs"]
mod service_control;
#[path = "bin/scheduler_probe/vault_rotation.rs"]
mod vault_rotation;
#[cfg(windows)]
#[path = "bin/scheduler_probe/windows_fence.rs"]
mod windows_fence;
#[cfg(windows)]
#[path = "bin/scheduler_probe/windows_notice.rs"]
mod windows_notice;
#[path = "bin/scheduler_probe/worker_review.rs"]
mod worker_review;
use crate::scheduler::durable::{
    DurableScheduler,
    editor::{Edit, EditorSession},
    messages::{MAX_MESSAGE_BYTES, MessageStore, prompt_digest},
    sqlite::SqliteCheckpointStore,
};
use ai_domain::{ConversationId, OwnerId, ProjectId, WorkspaceId};
use ai_tool_broker::Scope;
use sqlx::{
    Connection, SqliteConnection,
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqliteSynchronous},
};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read},
    path::{Component, Path, PathBuf},
    time::Duration,
};

const HELP:&str="Scheduler laboratory; explicit scope; local opt-in dispatch only
scheduler-probe init ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- NOW_MS PARALLEL --confirm-private
scheduler-probe preview ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- EDIT.json
scheduler-probe apply ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- EDIT.json GENERATION REVIEW_SHA --confirm-quiescent
scheduler-probe message-digest ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- PROMPT.txt
scheduler-probe message-preview ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- EDIT.json PROMPT.txt
scheduler-probe message-apply ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- EDIT.json PROMPT.txt MESSAGE_DIR GENERATION REVIEW_SHA --confirm-private-message
scheduler-probe message-verify ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- JOB REVISION_SHA MESSAGE_DIR
scheduler-probe message-vault-init ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- MESSAGE_DIR KEY_REF KEY_SHA --confirm-empty-vault
scheduler-probe sealed-message-apply ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- EDIT.json PROMPT.txt MESSAGE_DIR KEY_REF KEY_SHA GENERATION REVIEW_SHA --confirm-private-message
scheduler-probe sealed-message-verify ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- JOB REVISION_SHA MESSAGE_DIR KEY_REF KEY_SHA
scheduler-probe keyring-key-create ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- --confirm-os-keyring
scheduler-probe dispatch-review ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- JOB REVISION_SHA
scheduler-probe config-review ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- CONFIG.json
scheduler-probe worker-attempts ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- JOURNAL HOST_KEY HOST_SHA
scheduler-probe worker-result-read ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- JOURNAL HOST_KEY HOST_SHA WORKER_KEY WORKER_SHA FENCE.json REVIEW_SHA --confirm-show-plaintext
scheduler-probe worker-checkpoint-review ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- JOURNAL HOST_KEY HOST_SHA WORKER_KEY WORKER_SHA FENCE.json
scheduler-probe controlled-recovery-preview ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- JOURNAL HOST_KEY HOST_SHA WORKER_KEY WORKER_SHA FENCE.json quarantine|fail|cancel EVIDENCE_SHA|-
scheduler-probe controlled-recovery-apply ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- JOURNAL HOST_KEY HOST_SHA WORKER_KEY WORKER_SHA FENCE.json quarantine|fail|cancel EVIDENCE_SHA|- REVIEW_SHA --confirm-controlled-recovery
scheduler-probe worker-completion-repair ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- JOURNAL HOST_KEY HOST_SHA WORKER_KEY WORKER_SHA FENCE.json REVIEW_SHA --confirm-repair-receipt
scheduler-probe worker-checkpoint-verify ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- JOURNAL HOST_KEY HOST_SHA WORKER_KEY WORKER_SHA FENCE.json REVIEW_SHA
scheduler-probe history-audit ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- MESSAGE_DIR RESULT_DIR MESSAGE_KEY MESSAGE_SHA RESULT_KEY RESULT_SHA KEYS.json
scheduler-probe history-audit-verify ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- MESSAGE_DIR RESULT_DIR MESSAGE_KEY MESSAGE_SHA RESULT_KEY RESULT_SHA KEYS.json REVIEW_SHA
scheduler-probe message-ledger-preview ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- SOURCE KEY_REF KEY_SHA
scheduler-probe message-ledger-apply ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- SOURCE KEY_REF KEY_SHA REVIEW_SHA --confirm-reconcile-ledger
scheduler-probe message-restore-review ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- SOURCE KEY_REF KEY_SHA CANDIDATE_DIR
scheduler-probe message-delete-preview ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- SOURCE KEY_REF KEY_SHA JOB REVISION_SHA
scheduler-probe message-delete-apply ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- SOURCE KEY_REF KEY_SHA JOB REVISION_SHA REVIEW_SHA --confirm-delete-message
scheduler-probe message-delete-status ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- SOURCE KEY_REF KEY_SHA JOB REVISION_SHA
scheduler-probe message-deleted-review ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- SOURCE KEY_REF KEY_SHA
scheduler-probe result-ledger-keys ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|-
scheduler-probe message-retention-review ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- SOURCE KEY_REF KEY_SHA REVISIONS.json
scheduler-probe approval-retention-review ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- KEY_REF KEY_SHA
scheduler-probe result-archive-preview ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- SOURCE DEST KEY_REF KEY_SHA SELECTION.json
scheduler-probe result-archive-apply ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- SOURCE DEST KEY_REF KEY_SHA SELECTION.json REVIEW_SHA --confirm-copy
scheduler-probe result-ledger-preview ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|-
scheduler-probe result-ledger-apply ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- REVIEW_SHA --confirm-reconcile-ledger
scheduler-probe result-restore-review ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- CANDIDATE_DIR
scheduler-probe result-delete-preview ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- SOURCE KEY_REF KEY_SHA JOB DUE_MS
scheduler-probe result-delete-apply ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- SOURCE KEY_REF KEY_SHA JOB DUE_MS REVIEW_SHA --confirm-delete-result
scheduler-probe result-delete-status ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- SOURCE KEY_REF KEY_SHA JOB DUE_MS
scheduler-probe result-archive-verify ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- SOURCE DEST KEY_REF KEY_SHA REVIEW_SHA
scheduler-probe message-rotation-preview ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- SOURCE DEST OLD_KEY OLD_SHA NEW_KEY NEW_SHA REVISIONS.json
scheduler-probe message-rotation-apply ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- SOURCE DEST OLD_KEY OLD_SHA NEW_KEY NEW_SHA REVISIONS.json REVIEW_SHA --confirm-copy
scheduler-probe result-rotation-preview ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- SOURCE DEST OLD_KEY OLD_SHA NEW_KEY NEW_SHA
scheduler-probe result-rotation-apply ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- SOURCE DEST OLD_KEY OLD_SHA NEW_KEY NEW_SHA REVIEW_SHA --confirm-copy
scheduler-probe approval-rotation-preview ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- OLD_KEY OLD_SHA NEW_KEY NEW_SHA
scheduler-probe approval-rotation-apply ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- OLD_KEY OLD_SHA NEW_KEY NEW_SHA REVIEW_SHA --confirm-retire-authority
scheduler-probe approval-init ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- KEY_REF KEY_SHA --confirm-require-approval
scheduler-probe approval-issue ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- MESSAGE_DIR RESULT_DIR CONFIG.json CONFIG_SHA --confirm-issue
scheduler-probe approval-status ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- CONFIG_SHA
scheduler-probe approval-revoke ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- CONFIG_SHA --confirm-revoke
scheduler-probe controlled-series-preview ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- SERIES.json
scheduler-probe controlled-series-apply ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- SERIES.json GENERATION REVIEW_SHA --confirm-controlled-setup
scheduler-probe controlled-manage-preview ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- MANAGE.json
scheduler-probe controlled-manage-apply ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- MANAGE.json GENERATION REVIEW_SHA --confirm-controlled-manage
scheduler-probe controlled-local-preview ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- SETUP.json
scheduler-probe controlled-local-apply ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- SETUP.json GENERATION REVIEW_SHA --confirm-controlled-setup
scheduler-probe worker-journal-init ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- JOURNAL HOST_KEY HOST_SHA --confirm-empty-journal
scheduler-probe controlled-series-launch-review ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- MESSAGE_DIR JOURNAL MANIFEST.json
scheduler-probe serve-controlled-series ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- MESSAGE_DIR JOURNAL MANIFEST.json MANIFEST_SHA --confirm-controlled-series
scheduler-probe serve-controlled-local ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- MESSAGE_DIR JOURNAL CONFIG.json CONFIG_SHA --confirm-controlled-local
scheduler-probe serve-local ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- MESSAGE_DIR RESULT_DIR CONFIG.json CONFIG_SHA --confirm-local
scheduler-probe service-status ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- CONTROL_DIR
scheduler-probe service-request ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- CONTROL_DIR SESSION_SHA drain|cancel --confirm-stop
scheduler-probe result-key-create ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- NEW_KEY --confirm-private-key
scheduler-probe result-vault-init ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- RESULT_DIR KEY_FILE KEY_SHA --confirm-empty-vault
scheduler-probe result-status ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- RESULT_DIR JOB DUE_MS
scheduler-probe sealed-result-status ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- RESULT_DIR KEY_FILE KEY_SHA JOB DUE_MS
scheduler-probe sealed-result-export ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- RESULT_DIR KEY_FILE KEY_SHA JOB DUE_MS RESULT_SHA NEW_FILE --confirm-export
scheduler-probe sealed-recovery-preview ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- RESULT_DIR KEY_FILE KEY_SHA JOB DUE_MS quarantine|accept|fail|cancel
scheduler-probe sealed-recovery-apply ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- RESULT_DIR KEY_FILE KEY_SHA JOB DUE_MS quarantine|accept|fail|cancel REVIEW_SHA --confirm-worker-exited
scheduler-probe result-export ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- RESULT_DIR JOB DUE_MS RESULT_SHA NEW_FILE --confirm-export
scheduler-probe recovery-preview ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- RESULT_DIR JOB DUE_MS quarantine|accept|fail|cancel
scheduler-probe recovery-apply ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- RESULT_DIR JOB DUE_MS quarantine|accept|fail|cancel REVIEW_SHA --confirm-worker-exited
Windows/Linux desktop notifications (Windows registered RustOllama.Scheduler.Lab AUMID):
scheduler-probe notice-init ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- --confirm-private
scheduler-probe notice-adopt ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- --confirm-exclusive-source
scheduler-probe notice-status ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|-
scheduler-probe notice-drain ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- HELPER_SHA LIMIT --confirm-notify
scheduler-probe notice-receipts ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- AFTER|- THROUGH LIMIT
scheduler-probe notice-resolve ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- REVIEW_SHA accepted|discard --confirm-exclusive
scheduler-probe jobs ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- AFTER|- LIMIT
scheduler-probe job ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- JOB REVISION_SHA
scheduler-probe occurrences ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- JOB AFTER_DUE|- LIMIT
scheduler-probe history ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- AFTER_GENERATION LIMIT
scheduler-probe occurrence-history ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- JOB DUE_MS AFTER_GENERATION LIMIT
scheduler-probe attempts ROOT OWNER WORKSPACE PROJECT|- CONVERSATION|- JOB DUE_MS
EDIT.json is a bounded, private JSON enum: Register, Replace, Control, Advance or Extend.
Register/Replace accept Job (prompt/policy/revision digests; model/account references) and optional CalendarDraft.
Message material is private; sealed vaults require exact key, legacy is plaintext. KEY_REF is a private file or keyring:<id> with OS-keyring feature. No printing of text.\nNo provider call or product permission grant. Local serve claims only its approved job. Advance updates only laboratory clock.
Apply requires operator confirmation that no external scheduler/worker is using this root.
";
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
fn n<T: std::str::FromStr>(a: &str) -> Result<T> {
    a.parse().map_err(|_| "invalid number".into())
}
fn scope(a: &[String]) -> Result<Scope> {
    let [o, w, p, c] = a else {
        return Err("invalid scope".into());
    };
    Ok(Scope {
        owner: OwnerId::parse(o).map_err(|_| "invalid owner")?,
        workspace: WorkspaceId::parse(w).map_err(|_| "invalid workspace")?,
        project: if p == "-" {
            None
        } else {
            Some(ProjectId::parse(p).map_err(|_| "invalid project")?)
        },
        conversation: if c == "-" {
            None
        } else {
            Some(ConversationId::parse(c).map_err(|_| "invalid conversation")?)
        },
    })
}
fn optional(a: &str) -> Option<&str> {
    if a == "-" { None } else { Some(a) }
}
fn digest(a: &str) -> Result<[u8; 32]> {
    if a.len() != 64
        || !a
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err("invalid digest".into());
    }
    let mut out = [0; 32];
    for (i, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(&a[2 * i..2 * i + 2], 16)?;
    }
    Ok(out)
}
fn no_link(m: &fs::Metadata) -> Result<()> {
    if m.file_type().is_symlink() {
        return Err("unsafe path".into());
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if m.file_attributes() & 0x400 != 0 {
            return Err("reparse point".into());
        }
    }
    Ok(())
}
fn directory(p: &Path) -> Result<PathBuf> {
    let p = std::path::absolute(p)?;
    if p.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err("unsafe path".into());
    }
    for a in p.ancestors() {
        if !a.has_root() {
            continue;
        }
        let m = fs::symlink_metadata(a)?;
        no_link(&m)?;
        if !m.is_dir() {
            return Err("not directory".into());
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if fs::symlink_metadata(&p)?.permissions().mode() & 0o077 != 0 {
            return Err("private directory required".into());
        }
    }
    Ok(p.canonicalize()?)
}
fn private_file(p: &Path) -> Result<fs::Metadata> {
    let m = fs::symlink_metadata(p)?;
    no_link(&m)?;
    if !m.is_file() {
        return Err("not file".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if m.nlink() != 1 || m.mode() & 0o077 != 0 {
            return Err("private single-link file required".into());
        }
    }
    Ok(m)
}
fn optional_file(p: &Path) -> Result<()> {
    match fs::symlink_metadata(p) {
        Ok(_) => {
            private_file(p)?;
            Ok(())
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}
fn read_edit(p: &Path) -> Result<Edit> {
    directory(
        p.parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new(".")),
    )?;
    let m = private_file(p)?;
    const MAX: u64 = 128 * 1024;
    if m.len() == 0 || m.len() > MAX {
        return Err("edit file size".into());
    }
    let mut b = Vec::new();
    File::open(p)?.take(MAX + 1).read_to_end(&mut b)?;
    if b.len() as u64 != m.len() || b.len() as u64 > MAX {
        return Err("edit changed".into());
    }
    Ok(serde_json::from_slice(&b)?)
}
fn read_message(p: &Path) -> Result<String> {
    directory(
        p.parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new(".")),
    )?;
    let m = private_file(p)?;
    if m.len() == 0 || m.len() > MAX_MESSAGE_BYTES as u64 {
        return Err("message size".into());
    }
    let mut raw = Vec::new();
    File::open(p)?
        .take(MAX_MESSAGE_BYTES as u64 + 1)
        .read_to_end(&mut raw)?;
    if raw.len() as u64 != m.len() {
        return Err("message changed".into());
    }
    let text = String::from_utf8(raw).map_err(|_| "invalid UTF-8 message")?;
    prompt_digest(&text).map_err(error)?;
    Ok(text)
}
fn message_registry(root: &Root, path: &Path) -> Result<Option<PathBuf>> {
    let Some(value) = std::env::var_os("RUSTOLLAMA_SCHEDULER_MESSAGE_TOMBSTONES") else {
        return Ok(None);
    };
    let p = directory(Path::new(&value))?;
    for other in [root.path.as_path(), path] {
        if p.starts_with(other) || other.starts_with(&p) {
            return Err("message registry overlaps scheduler or vault".into());
        }
    }
    if let Some(value) = std::env::var_os("RUSTOLLAMA_SCHEDULER_TOMBSTONES") {
        let other = directory(Path::new(&value))?;
        if p.starts_with(&other) || other.starts_with(&p) {
            return Err("message and result registries must be separate".into());
        }
    }
    Ok(Some(p))
}
fn message_store(root: &Root, path: &Path) -> Result<MessageStore> {
    let p = directory(path)?;
    if p.starts_with(&root.path) || root.path.starts_with(&p) {
        return Err("separate message directory required".into());
    }
    if message_registry(root, &p)?.is_some() {
        return Err("configured message registry requires sealed mode".into());
    }
    MessageStore::open(&p).map_err(error)
}
fn sealed_message_store(
    root: &Root,
    path: &Path,
    scope: &Scope,
    spec: &sealed_result::KeySpec,
    init: bool,
) -> Result<MessageStore> {
    let p = directory(path)?;
    if p.starts_with(&root.path) || root.path.starts_with(&p) {
        return Err("separate message directory required".into());
    }
    let registry = message_registry(root, &p)?;
    let mut roots = vec![root.path.as_path(), p.as_path()];
    if let Some(r) = &registry {
        roots.push(r.as_path());
    }
    let key = sealed_result::key(spec, &roots)?;
    if init {
        if registry.is_some() {
            return Err(
                "initialize empty vault before configuring registry, then reconcile".into(),
            );
        }
        MessageStore::initialize_sealed(&p, scope, key, true).map_err(error)
    } else {
        MessageStore::open_sealed_with_registry(&p, scope, key, registry.as_deref()).map_err(error)
    }
}
struct Root {
    path: PathBuf,
    _lease: File,
}
impl Root {
    /// Read-side consumers must never initialize an unrecognized scheduler root.
    fn lock_existing(path: &Path) -> Result<Self> {
        let path = directory(path)?;
        let p = path.join("scheduler-editor.lock");
        private_file(&p)?;
        let f = OpenOptions::new().read(true).write(true).open(&p)?;
        fs2::FileExt::try_lock_exclusive(&f)?;
        Ok(Self { path, _lease: f })
    }

    fn lock(path: &Path) -> Result<Self> {
        let path = directory(path)?;
        let p = path.join("scheduler-editor.lock");
        optional_file(&p)?;
        let mut opts = OpenOptions::new();
        opts.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let f = opts.open(&p)?;
        private_file(&p)?;
        fs2::FileExt::try_lock_exclusive(&f)?;
        Ok(Self { path, _lease: f })
    }
    async fn connect(&self, init: bool, read_only: bool) -> Result<SqliteConnection> {
        let db = self.path.join("scheduler.sqlite3");
        for suffix in ["-wal", "-shm", "-journal"] {
            let p = self.path.join(format!("scheduler.sqlite3{suffix}"));
            optional_file(&p)?;
            if init && p.exists() {
                return Err("unexpected SQLite sidecar".into());
            }
        }
        if init {
            let mut opts = OpenOptions::new();
            opts.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.mode(0o600);
            }
            opts.open(&db)?.sync_all()?;
        }
        private_file(&db)?;
        let mut opts = SqliteConnectOptions::new()
            .filename(db)
            .create_if_missing(false)
            .read_only(read_only)
            .foreign_keys(true)
            .busy_timeout(Duration::from_secs(2));
        if !read_only {
            opts = opts
                .journal_mode(SqliteJournalMode::Delete)
                .synchronous(SqliteSynchronous::Full);
        }
        Ok(SqliteConnection::connect_with(&opts).await?)
    }
}
fn output<T: serde::Serialize>(x: &T) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(x)?);
    Ok(())
}
fn error(e: impl std::fmt::Debug) -> Box<dyn std::error::Error> {
    format!("scheduler rejected: {e:?}").into()
}
/// Explicit opt-in local host entry; caller owns its runtime and process lifecycle.
/// No product authorization, default service or IPC is activated here.
pub async fn run(a: &[String]) -> std::result::Result<(), Box<dyn std::error::Error>> {
    if a.is_empty() || (a.len() == 1 && a[0] == "--help") {
        print!("{HELP}");
        return Ok(());
    }
    if a.len() < 6 {
        return Err(HELP.into());
    }
    let scope = scope(&a[2..6])?;
    let cmd = a[0].as_str();
    let tail = &a[6..];
    // Validate shape, confirmations, and all external input before DB effects.
    match (cmd, tail) {
        ("init", [now, parallel, c]) if c == "--confirm-private" => {
            let now = n(now)?;
            let parallel = n::<usize>(parallel)?;
            if !(1..=16).contains(&parallel) {
                return Err("parallel limit".into());
            }
            let root = Root::lock(Path::new(&a[1]))?;
            let mut conn = root.connect(true, false).await?;
            let store = SqliteCheckpointStore::install(&mut conn)
                .await
                .map_err(error)?;
            let q = DurableScheduler::initialize(store, scope, now, parallel)
                .await
                .map_err(error)?;
            output(
                &serde_json::json!({"generation":q.generation().map_err(error)?,"dispatch":false}),
            )?;
            drop(q);
            conn.close().await?;
        }
        ("preview", [edit]) => {
            let edit = read_edit(Path::new(edit))?;
            let root = Root::lock(Path::new(&a[1]))?;
            let mut conn = root.connect(false, true).await?;
            let store = SqliteCheckpointStore::open(&mut conn)
                .await
                .map_err(error)?;
            let q = EditorSession::open(store, scope).await.map_err(error)?;
            output(&q.preview(&edit).map_err(error)?)?;
            drop(q);
            conn.close().await?;
        }
        ("apply", [edit, g, h, c]) if c == "--confirm-quiescent" => {
            let edit = read_edit(Path::new(edit))?;
            let generation = n(g)?;
            digest(h)?;
            let root = Root::lock(Path::new(&a[1]))?;
            let mut conn = root.connect(false, false).await?;
            let store = SqliteCheckpointStore::open(&mut conn)
                .await
                .map_err(error)?;
            let mut q = EditorSession::open(store, scope).await.map_err(error)?;
            output(&q.apply(&edit, generation, h, true).await.map_err(error)?)?;
            drop(q);
            conn.close().await?;
        }
        ("message-digest", [prompt]) => {
            let text = read_message(Path::new(prompt))?;
            output(
                &serde_json::json!({"prompt":prompt_digest(&text).map_err(error)?,"bytes":text.len()}),
            )?;
        }
        ("message-preview", [edit, prompt]) => {
            let edit = read_edit(Path::new(edit))?;
            let text = read_message(Path::new(prompt))?;
            let root = Root::lock(Path::new(&a[1]))?;
            let mut conn = root.connect(false, true).await?;
            let store = SqliteCheckpointStore::open(&mut conn)
                .await
                .map_err(error)?;
            let q = EditorSession::open(store, scope).await.map_err(error)?;
            let (review, message) = q.preview_message(&edit, &text).map_err(error)?;
            output(&serde_json::json!({"review":review,"message":message}))?;
            drop(q);
            conn.close().await?;
        }
        ("message-apply", [edit, prompt, messages, g, h, c])
            if c == "--confirm-private-message" =>
        {
            let edit = read_edit(Path::new(edit))?;
            let text = read_message(Path::new(prompt))?;
            let generation = n(g)?;
            digest(h)?;
            let root = Root::lock(Path::new(&a[1]))?;
            let messages = message_store(&root, Path::new(messages))?;
            let mut conn = root.connect(false, false).await?;
            let store = SqliteCheckpointStore::open(&mut conn)
                .await
                .map_err(error)?;
            let mut q = EditorSession::open(store, scope).await.map_err(error)?;
            let (review, message) = q
                .apply_message(&edit, &text, &messages, generation, h, true)
                .await
                .map_err(error)?;
            output(&serde_json::json!({"review":review,"message":message}))?;
            drop(q);
            conn.close().await?;
        }
        ("keyring-key-create", [c]) if c == "--confirm-os-keyring" => {
            let root = Root::lock(Path::new(&a[1]))?;
            let mut conn = root.connect(false, true).await?;
            let store = SqliteCheckpointStore::open(&mut conn)
                .await
                .map_err(error)?;
            let q = crate::scheduler::durable::recovery::RecoverySession::open(store, scope)
                .await
                .map_err(error)?;
            drop(q);
            conn.close().await?;
            sealed_result::create_os_key()?;
        }
        ("message-vault-init", [messages, key, sha, c]) if c == "--confirm-empty-vault" => {
            let root = Root::lock(Path::new(&a[1]))?;
            let mut conn = root.connect(false, true).await?;
            let store = SqliteCheckpointStore::open(&mut conn)
                .await
                .map_err(error)?;
            let q =
                crate::scheduler::durable::recovery::RecoverySession::open(store, scope.clone())
                    .await
                    .map_err(error)?;
            drop(q);
            conn.close().await?;
            let spec = sealed_result::KeySpec {
                path: PathBuf::from(key),
                sha256: sha.clone(),
            };
            let _messages = sealed_message_store(&root, Path::new(messages), &scope, &spec, true)?;
            output(
                &serde_json::json!({"sealed":true,"key_sha256":sha,"existing_messages_migrated":false}),
            )?;
        }
        ("sealed-message-apply", [edit, prompt, messages, key, sha, g, h, c])
            if c == "--confirm-private-message" =>
        {
            let edit = read_edit(Path::new(edit))?;
            let text = zeroize::Zeroizing::new(read_message(Path::new(prompt))?);
            let generation = n(g)?;
            digest(h)?;
            let root = Root::lock(Path::new(&a[1]))?;
            let spec = sealed_result::KeySpec {
                path: PathBuf::from(key),
                sha256: sha.clone(),
            };
            let messages = sealed_message_store(&root, Path::new(messages), &scope, &spec, false)?;
            let mut conn = root.connect(false, false).await?;
            let store = SqliteCheckpointStore::open(&mut conn)
                .await
                .map_err(error)?;
            let mut q = EditorSession::open(store, scope).await.map_err(error)?;
            let (review, message) = q
                .apply_message(&edit, &text, &messages, generation, h, true)
                .await
                .map_err(error)?;
            output(&serde_json::json!({"review":review,"message":message,"sealed":true}))?;
            drop(q);
            conn.close().await?;
        }
        ("sealed-message-verify", [id, rev, messages, key, sha]) => {
            let rev = digest(rev)?;
            let root = Root::lock(Path::new(&a[1]))?;
            let spec = sealed_result::KeySpec {
                path: PathBuf::from(key),
                sha256: sha.clone(),
            };
            let messages = sealed_message_store(&root, Path::new(messages), &scope, &spec, false)?;
            let mut conn = root.connect(false, true).await?;
            let mut s = SqliteCheckpointStore::open(&mut conn)
                .await
                .map_err(error)?;
            let job = s
                .revision(&scope, id, rev)
                .await
                .map_err(error)?
                .ok_or("job revision missing")?;
            output(
                &serde_json::json!({"message":messages.verify(&scope,&job).map_err(error)?,"sealed":true}),
            )?;
            drop(s);
            conn.close().await?;
        }
        ("message-verify", [id, rev, messages]) => {
            let rev = digest(rev)?;
            let root = Root::lock(Path::new(&a[1]))?;
            let messages = message_store(&root, Path::new(messages))?;
            let mut conn = root.connect(false, true).await?;
            let mut s = SqliteCheckpointStore::open(&mut conn)
                .await
                .map_err(error)?;
            let job = s
                .revision(&scope, id, rev)
                .await
                .map_err(error)?
                .ok_or("job revision missing")?;
            output(&messages.verify(&scope, &job).map_err(error)?)?;
            drop(s);
            conn.close().await?;
        }
        ("dispatch-review", [id, rev]) => {
            let rev = digest(rev)?;
            let root = Root::lock(Path::new(&a[1]))?;
            let mut conn = root.connect(false, true).await?;
            let mut s = SqliteCheckpointStore::open(&mut conn)
                .await
                .map_err(error)?;
            let job = s
                .revision(&scope, id, rev)
                .await
                .map_err(error)?
                .ok_or("job missing")?;
            output(
                &crate::scheduler::durable::dispatch::job_binding(&scope, &job).map_err(error)?,
            )?;
            drop(s);
            conn.close().await?;
        }
        ("config-review", [config]) => {
            let root = Root::lock(Path::new(&a[1]))?;
            local_dispatch::review(&root, &scope, Path::new(config)).await?;
        }
        (
            "controlled-recovery-preview",
            [journal, hkey, hsha, wkey, wsha, fence, action, evidence],
        ) => {
            let root = Root::lock(Path::new(&a[1]))?;
            let host = sealed_result::KeySpec {
                path: PathBuf::from(hkey),
                sha256: hsha.clone(),
            };
            let worker = sealed_result::KeySpec {
                path: PathBuf::from(wkey),
                sha256: wsha.clone(),
            };
            worker_review::recover(
                &root,
                &scope,
                Path::new(journal),
                &host,
                &worker,
                Path::new(fence),
                action,
                if evidence == "-" {
                    None
                } else {
                    Some(evidence.as_str())
                },
                None,
            )
            .await?;
        }
        (
            "controlled-recovery-apply",
            [
                journal,
                hkey,
                hsha,
                wkey,
                wsha,
                fence,
                action,
                evidence,
                review,
                c,
            ],
        ) if c == "--confirm-controlled-recovery" => {
            let root = Root::lock(Path::new(&a[1]))?;
            let host = sealed_result::KeySpec {
                path: PathBuf::from(hkey),
                sha256: hsha.clone(),
            };
            let worker = sealed_result::KeySpec {
                path: PathBuf::from(wkey),
                sha256: wsha.clone(),
            };
            worker_review::recover(
                &root,
                &scope,
                Path::new(journal),
                &host,
                &worker,
                Path::new(fence),
                action,
                if evidence == "-" {
                    None
                } else {
                    Some(evidence.as_str())
                },
                Some(review),
            )
            .await?;
        }
        ("worker-completion-repair", [journal, hkey, hsha, wkey, wsha, fence, review, c])
            if c == "--confirm-repair-receipt" =>
        {
            let root = Root::lock(Path::new(&a[1]))?;
            let host = sealed_result::KeySpec {
                path: PathBuf::from(hkey),
                sha256: hsha.clone(),
            };
            let worker = sealed_result::KeySpec {
                path: PathBuf::from(wkey),
                sha256: wsha.clone(),
            };
            worker_review::repair(
                &root,
                &scope,
                Path::new(journal),
                &host,
                &worker,
                Path::new(fence),
                review,
            )
            .await?;
        }
        ("worker-attempts", [journal, key, sha]) => {
            let root = Root::lock(Path::new(&a[1]))?;
            let spec = sealed_result::KeySpec {
                path: PathBuf::from(key),
                sha256: sha.clone(),
            };
            worker_review::attempts(&root, &scope, Path::new(journal), &spec)?;
        }
        ("worker-result-read", [journal, hkey, hsha, wkey, wsha, fence, review, c])
            if c == "--confirm-show-plaintext" =>
        {
            let root = Root::lock(Path::new(&a[1]))?;
            let host = sealed_result::KeySpec {
                path: PathBuf::from(hkey),
                sha256: hsha.clone(),
            };
            let worker = sealed_result::KeySpec {
                path: PathBuf::from(wkey),
                sha256: wsha.clone(),
            };
            worker_review::result_read(
                &root,
                &scope,
                Path::new(journal),
                &host,
                &worker,
                Path::new(fence),
                review,
            )
            .await?;
        }
        ("worker-checkpoint-review", [journal, hkey, hsha, wkey, wsha, fence]) => {
            let root = Root::lock(Path::new(&a[1]))?;
            let host = sealed_result::KeySpec {
                path: PathBuf::from(hkey),
                sha256: hsha.clone(),
            };
            let worker = sealed_result::KeySpec {
                path: PathBuf::from(wkey),
                sha256: wsha.clone(),
            };
            worker_review::review(
                &root,
                &scope,
                Path::new(journal),
                &host,
                &worker,
                Path::new(fence),
                None,
            )
            .await?;
        }
        ("worker-checkpoint-verify", [journal, hkey, hsha, wkey, wsha, fence, review]) => {
            let root = Root::lock(Path::new(&a[1]))?;
            let host = sealed_result::KeySpec {
                path: PathBuf::from(hkey),
                sha256: hsha.clone(),
            };
            let worker = sealed_result::KeySpec {
                path: PathBuf::from(wkey),
                sha256: wsha.clone(),
            };
            worker_review::review(
                &root,
                &scope,
                Path::new(journal),
                &host,
                &worker,
                Path::new(fence),
                Some(review),
            )
            .await?;
        }
        ("history-audit", [messages, results, mkey, msha, rkey, rsha, manifest]) => {
            let root = Root::lock(Path::new(&a[1]))?;
            let msg = sealed_result::KeySpec {
                path: PathBuf::from(mkey),
                sha256: msha.clone(),
            };
            let res = sealed_result::KeySpec {
                path: PathBuf::from(rkey),
                sha256: rsha.clone(),
            };
            history_audit::audit(
                &root,
                &scope,
                Path::new(messages),
                Path::new(results),
                &msg,
                &res,
                Path::new(manifest),
                None,
            )
            .await?;
        }
        ("history-audit-verify", [messages, results, mkey, msha, rkey, rsha, manifest, review]) => {
            let root = Root::lock(Path::new(&a[1]))?;
            let msg = sealed_result::KeySpec {
                path: PathBuf::from(mkey),
                sha256: msha.clone(),
            };
            let res = sealed_result::KeySpec {
                path: PathBuf::from(rkey),
                sha256: rsha.clone(),
            };
            history_audit::audit(
                &root,
                &scope,
                Path::new(messages),
                Path::new(results),
                &msg,
                &res,
                Path::new(manifest),
                Some(review),
            )
            .await?;
        }
        ("message-ledger-preview", [src, key, sha]) => {
            let root = Root::lock(Path::new(&a[1]))?;
            let spec = sealed_result::KeySpec {
                path: PathBuf::from(key),
                sha256: sha.clone(),
            };
            vault_rotation::reconcile_messages(&root, &scope, Path::new(src), &spec, None).await?;
        }
        ("message-ledger-apply", [src, key, sha, review, c])
            if c == "--confirm-reconcile-ledger" =>
        {
            let root = Root::lock(Path::new(&a[1]))?;
            let spec = sealed_result::KeySpec {
                path: PathBuf::from(key),
                sha256: sha.clone(),
            };
            vault_rotation::reconcile_messages(&root, &scope, Path::new(src), &spec, Some(review))
                .await?;
        }
        ("message-restore-review", [src, key, sha, candidate]) => {
            let root = Root::lock(Path::new(&a[1]))?;
            let spec = sealed_result::KeySpec {
                path: PathBuf::from(key),
                sha256: sha.clone(),
            };
            vault_rotation::restore_messages(
                &root,
                &scope,
                Path::new(src),
                &spec,
                Path::new(candidate),
            )
            .await?;
        }
        ("message-delete-preview", [src, key, sha, job, rev]) => {
            let root = Root::lock(Path::new(&a[1]))?;
            let spec = sealed_result::KeySpec {
                path: PathBuf::from(key),
                sha256: sha.clone(),
            };
            vault_rotation::delete_message(
                &root,
                &scope,
                Path::new(src),
                &spec,
                job,
                digest(rev)?,
                None,
                false,
            )
            .await?;
        }
        ("message-delete-apply", [src, key, sha, job, rev, review, c])
            if c == "--confirm-delete-message" =>
        {
            let root = Root::lock(Path::new(&a[1]))?;
            let spec = sealed_result::KeySpec {
                path: PathBuf::from(key),
                sha256: sha.clone(),
            };
            vault_rotation::delete_message(
                &root,
                &scope,
                Path::new(src),
                &spec,
                job,
                digest(rev)?,
                Some(review),
                false,
            )
            .await?;
        }
        ("message-delete-status", [src, key, sha, job, rev]) => {
            let root = Root::lock(Path::new(&a[1]))?;
            let spec = sealed_result::KeySpec {
                path: PathBuf::from(key),
                sha256: sha.clone(),
            };
            vault_rotation::delete_message(
                &root,
                &scope,
                Path::new(src),
                &spec,
                job,
                digest(rev)?,
                None,
                true,
            )
            .await?;
        }
        ("message-deleted-review", [src, key, sha]) => {
            let root = Root::lock(Path::new(&a[1]))?;
            let spec = sealed_result::KeySpec {
                path: PathBuf::from(key),
                sha256: sha.clone(),
            };
            vault_rotation::deleted_messages(&root, &scope, Path::new(src), &spec).await?;
        }
        ("result-ledger-keys", []) => {
            let root = Root::lock(Path::new(&a[1]))?;
            local_recovery::ledger_keys(&root, &scope).await?;
        }
        ("message-retention-review", [src, key, sha, manifest]) => {
            let root = Root::lock(Path::new(&a[1]))?;
            let spec = sealed_result::KeySpec {
                path: PathBuf::from(key),
                sha256: sha.clone(),
            };
            vault_rotation::review_messages(
                &root,
                &scope,
                Path::new(src),
                &spec,
                Path::new(manifest),
            )
            .await?;
        }
        ("approval-retention-review", [key, sha]) => {
            let root = Root::lock(Path::new(&a[1]))?;
            let mut conn = root.connect(false, true).await?;
            let store = SqliteCheckpointStore::open(&mut conn)
                .await
                .map_err(error)?;
            let q = EditorSession::open(store, scope.clone())
                .await
                .map_err(error)?;
            drop(q);
            conn.close().await?;
            let spec = sealed_result::KeySpec {
                path: PathBuf::from(key),
                sha256: sha.clone(),
            };
            local_approval::retention_review(&root, &scope, &spec)?;
        }
        ("result-archive-preview", [src, dst, key, sha, selection]) => {
            let spec = sealed_result::KeySpec {
                path: PathBuf::from(key),
                sha256: sha.clone(),
            };
            local_recovery::archive(
                Path::new(&a[1]),
                scope,
                Path::new(src),
                Path::new(dst),
                &spec,
                Some(Path::new(selection)),
                None,
            )
            .await?;
        }
        ("result-archive-apply", [src, dst, key, sha, selection, review, c])
            if c == "--confirm-copy" =>
        {
            let spec = sealed_result::KeySpec {
                path: PathBuf::from(key),
                sha256: sha.clone(),
            };
            local_recovery::archive(
                Path::new(&a[1]),
                scope,
                Path::new(src),
                Path::new(dst),
                &spec,
                Some(Path::new(selection)),
                Some(review),
            )
            .await?;
        }
        ("result-ledger-preview", []) => {
            let root = Root::lock(Path::new(&a[1]))?;
            local_recovery::reconcile_ledger(&root, &scope, None).await?;
        }
        ("result-ledger-apply", [review, c]) if c == "--confirm-reconcile-ledger" => {
            let root = Root::lock(Path::new(&a[1]))?;
            local_recovery::reconcile_ledger(&root, &scope, Some(review)).await?;
        }
        ("result-restore-review", [candidate]) => {
            let root = Root::lock(Path::new(&a[1]))?;
            local_recovery::restore_ledger_review(&root, &scope, Path::new(candidate)).await?;
        }
        ("result-delete-preview", [src, key, sha, job, due]) => {
            let spec = sealed_result::KeySpec {
                path: PathBuf::from(key),
                sha256: sha.clone(),
            };
            local_recovery::delete_result(
                Path::new(&a[1]),
                scope,
                Path::new(src),
                &spec,
                job,
                n(due)?,
                None,
                false,
            )
            .await?;
        }
        ("result-delete-apply", [src, key, sha, job, due, review, c])
            if c == "--confirm-delete-result" =>
        {
            let spec = sealed_result::KeySpec {
                path: PathBuf::from(key),
                sha256: sha.clone(),
            };
            local_recovery::delete_result(
                Path::new(&a[1]),
                scope,
                Path::new(src),
                &spec,
                job,
                n(due)?,
                Some(review),
                false,
            )
            .await?;
        }
        ("result-delete-status", [src, key, sha, job, due]) => {
            let spec = sealed_result::KeySpec {
                path: PathBuf::from(key),
                sha256: sha.clone(),
            };
            local_recovery::delete_result(
                Path::new(&a[1]),
                scope,
                Path::new(src),
                &spec,
                job,
                n(due)?,
                None,
                true,
            )
            .await?;
        }
        ("result-archive-verify", [src, dst, key, sha, review]) => {
            let spec = sealed_result::KeySpec {
                path: PathBuf::from(key),
                sha256: sha.clone(),
            };
            local_recovery::archive(
                Path::new(&a[1]),
                scope,
                Path::new(src),
                Path::new(dst),
                &spec,
                None,
                Some(review),
            )
            .await?;
        }
        ("message-rotation-preview", [src, dst, old, oldsha, new, newsha, manifest]) => {
            let root = Root::lock(Path::new(&a[1]))?;
            let old = sealed_result::KeySpec {
                path: PathBuf::from(old),
                sha256: oldsha.clone(),
            };
            let new = sealed_result::KeySpec {
                path: PathBuf::from(new),
                sha256: newsha.clone(),
            };
            vault_rotation::messages(
                &root,
                &scope,
                Path::new(src),
                Path::new(dst),
                &old,
                &new,
                Path::new(manifest),
                None,
            )
            .await?;
        }
        ("message-rotation-apply", [src, dst, old, oldsha, new, newsha, manifest, review, c])
            if c == "--confirm-copy" =>
        {
            let root = Root::lock(Path::new(&a[1]))?;
            let old = sealed_result::KeySpec {
                path: PathBuf::from(old),
                sha256: oldsha.clone(),
            };
            let new = sealed_result::KeySpec {
                path: PathBuf::from(new),
                sha256: newsha.clone(),
            };
            vault_rotation::messages(
                &root,
                &scope,
                Path::new(src),
                Path::new(dst),
                &old,
                &new,
                Path::new(manifest),
                Some(review),
            )
            .await?;
        }
        ("result-rotation-preview", [src, dst, old, oldsha, new, newsha]) => {
            let root = Root::lock(Path::new(&a[1]))?;
            let old = sealed_result::KeySpec {
                path: PathBuf::from(old),
                sha256: oldsha.clone(),
            };
            let new = sealed_result::KeySpec {
                path: PathBuf::from(new),
                sha256: newsha.clone(),
            };
            vault_rotation::results(
                &root,
                &scope,
                Path::new(src),
                Path::new(dst),
                &old,
                &new,
                None,
            )
            .await?;
        }
        ("result-rotation-apply", [src, dst, old, oldsha, new, newsha, review, c])
            if c == "--confirm-copy" =>
        {
            let root = Root::lock(Path::new(&a[1]))?;
            let old = sealed_result::KeySpec {
                path: PathBuf::from(old),
                sha256: oldsha.clone(),
            };
            let new = sealed_result::KeySpec {
                path: PathBuf::from(new),
                sha256: newsha.clone(),
            };
            vault_rotation::results(
                &root,
                &scope,
                Path::new(src),
                Path::new(dst),
                &old,
                &new,
                Some(review),
            )
            .await?;
        }
        ("approval-rotation-preview", [old, oldsha, new, newsha]) => {
            let root = Root::lock(Path::new(&a[1]))?;
            let mut conn = root.connect(false, true).await?;
            let store = SqliteCheckpointStore::open(&mut conn)
                .await
                .map_err(error)?;
            let q = EditorSession::open(store, scope.clone())
                .await
                .map_err(error)?;
            drop(q);
            conn.close().await?;
            let old = sealed_result::KeySpec {
                path: PathBuf::from(old),
                sha256: oldsha.clone(),
            };
            let new = sealed_result::KeySpec {
                path: PathBuf::from(new),
                sha256: newsha.clone(),
            };
            local_approval::rotate(&root, &scope, &old, &new, None)?;
        }
        ("approval-rotation-apply", [old, oldsha, new, newsha, review, c])
            if c == "--confirm-retire-authority" =>
        {
            let root = Root::lock(Path::new(&a[1]))?;
            let mut conn = root.connect(false, true).await?;
            let store = SqliteCheckpointStore::open(&mut conn)
                .await
                .map_err(error)?;
            let q = EditorSession::open(store, scope.clone())
                .await
                .map_err(error)?;
            drop(q);
            conn.close().await?;
            let old = sealed_result::KeySpec {
                path: PathBuf::from(old),
                sha256: oldsha.clone(),
            };
            let new = sealed_result::KeySpec {
                path: PathBuf::from(new),
                sha256: newsha.clone(),
            };
            local_approval::rotate(&root, &scope, &old, &new, Some(review))?;
        }
        ("approval-init", [key, sha, c]) if c == "--confirm-require-approval" => {
            let root = Root::lock(Path::new(&a[1]))?;
            let mut conn = root.connect(false, true).await?;
            let store = SqliteCheckpointStore::open(&mut conn)
                .await
                .map_err(error)?;
            let q =
                crate::scheduler::durable::recovery::RecoverySession::open(store, scope.clone())
                    .await
                    .map_err(error)?;
            drop(q);
            conn.close().await?;
            let spec = sealed_result::KeySpec {
                path: PathBuf::from(key),
                sha256: sha.clone(),
            };
            local_approval::init(&root, &scope, &spec)?;
        }
        ("approval-issue", [messages, results, config, sha, c]) if c == "--confirm-issue" => {
            digest(sha)?;
            let root = Root::lock(Path::new(&a[1]))?;
            local_dispatch::issue_approval(
                &root,
                &scope,
                Path::new(messages),
                Path::new(results),
                Path::new(config),
                sha,
            )
            .await?;
        }
        ("approval-status", [sha]) => {
            let root = Root::lock(Path::new(&a[1]))?;
            local_approval::status(&root, &scope, sha, false)?;
        }
        ("approval-revoke", [sha, c]) if c == "--confirm-revoke" => {
            let root = Root::lock(Path::new(&a[1]))?;
            local_approval::status(&root, &scope, sha, true)?;
        }
        ("controlled-series-preview", [setup]) => {
            let root = Root::lock(Path::new(&a[1]))?;
            controlled_setup::manage(&root, &scope, Path::new(setup), true, None).await?;
        }
        ("controlled-series-apply", [setup, g, review, c]) if c == "--confirm-controlled-setup" => {
            let root = Root::lock(Path::new(&a[1]))?;
            controlled_setup::manage(&root, &scope, Path::new(setup), true, Some((n(g)?, review)))
                .await?;
        }
        ("controlled-manage-preview", [setup]) => {
            let root = Root::lock(Path::new(&a[1]))?;
            controlled_setup::manage(&root, &scope, Path::new(setup), false, None).await?;
        }
        ("controlled-manage-apply", [setup, g, review, c])
            if c == "--confirm-controlled-manage" =>
        {
            let root = Root::lock(Path::new(&a[1]))?;
            controlled_setup::manage(
                &root,
                &scope,
                Path::new(setup),
                false,
                Some((n(g)?, review)),
            )
            .await?;
        }
        ("controlled-local-preview", [setup]) => {
            let root = Root::lock(Path::new(&a[1]))?;
            controlled_setup::setup(&root, &scope, Path::new(setup), None).await?;
        }
        ("controlled-local-apply", [setup, g, review, c]) if c == "--confirm-controlled-setup" => {
            let root = Root::lock(Path::new(&a[1]))?;
            controlled_setup::setup(&root, &scope, Path::new(setup), Some((n(g)?, review))).await?;
        }
        ("worker-journal-init", [journal, key, sha, c]) if c == "--confirm-empty-journal" => {
            let root = Root::lock(Path::new(&a[1]))?;
            let spec = sealed_result::KeySpec {
                path: PathBuf::from(key),
                sha256: sha.clone(),
            };
            controlled_setup::init_journal(&root, &scope, Path::new(journal), &spec).await?;
        }
        ("controlled-series-launch-review", [messages, journal, manifest]) => {
            let root = Root::lock(Path::new(&a[1]))?;
            local_dispatch::series_review(
                &root,
                &scope,
                Path::new(messages),
                Path::new(journal),
                Path::new(manifest),
            )
            .await?;
        }
        ("serve-controlled-series", [messages, journal, manifest, sha, c])
            if c == "--confirm-controlled-series" =>
        {
            digest(sha)?;
            local_dispatch::serve_series(
                Path::new(&a[1]),
                scope,
                Path::new(messages),
                Path::new(journal),
                Path::new(manifest),
                sha,
            )
            .await?;
        }
        ("serve-controlled-local", [messages, journal, config, sha, c])
            if c == "--confirm-controlled-local" =>
        {
            digest(sha)?;
            local_dispatch::serve_controlled(
                Path::new(&a[1]),
                scope,
                Path::new(messages),
                Path::new(journal),
                Path::new(config),
                sha,
            )
            .await?;
        }
        ("serve-local", [messages, results, config, sha, c]) if c == "--confirm-local" => {
            digest(sha)?;
            local_dispatch::serve(
                Path::new(&a[1]),
                scope,
                Path::new(messages),
                Path::new(results),
                Path::new(config),
                sha,
            )
            .await?;
        }
        ("service-status", [control]) => {
            service_control::status(Path::new(&a[1]), Path::new(control), &scope)?;
        }
        ("service-request", [control, sha, mode, confirm]) if confirm == "--confirm-stop" => {
            service_control::request(Path::new(&a[1]), Path::new(control), &scope, sha, mode)?;
        }
        ("result-key-create", [key, c]) if c == "--confirm-private-key" => {
            let root = Root::lock(Path::new(&a[1]))?;
            sealed_result::create_key(&root.path, Path::new(key))?;
        }
        ("result-vault-init", [results, key, sha, c]) if c == "--confirm-empty-vault" => {
            let root = Root::lock(Path::new(&a[1]))?;
            let result_path = directory(Path::new(results))?;
            if result_path.starts_with(&root.path) || root.path.starts_with(&result_path) {
                return Err("distinct roots required".into());
            }
            let results = Root::lock(&result_path)?;
            let spec = sealed_result::KeySpec {
                path: PathBuf::from(key),
                sha256: sha.clone(),
            };
            // Confirm scope exists before binding a new result vault.
            let mut conn = root.connect(false, true).await?;
            let store = SqliteCheckpointStore::open(&mut conn)
                .await
                .map_err(error)?;
            let q =
                crate::scheduler::durable::recovery::RecoverySession::open(store, scope.clone())
                    .await
                    .map_err(error)?;
            drop(q);
            conn.close().await?;
            sealed_result::init(&root, &results, &scope, &spec)?;
        }
        ("sealed-result-status", [results, key, sha, job, due]) => {
            let spec = sealed_result::KeySpec {
                path: PathBuf::from(key),
                sha256: sha.clone(),
            };
            local_recovery::status(
                Path::new(&a[1]),
                scope,
                Path::new(results),
                job,
                n(due)?,
                Some(&spec),
            )
            .await?;
        }
        ("sealed-result-export", [results, key, sha, job, due, expected, destination, c])
            if c == "--confirm-export" =>
        {
            digest(expected)?;
            let spec = sealed_result::KeySpec {
                path: PathBuf::from(key),
                sha256: sha.clone(),
            };
            local_recovery::export(
                Path::new(&a[1]),
                scope,
                Path::new(results),
                job,
                n(due)?,
                expected,
                Path::new(destination),
                Some(&spec),
            )
            .await?;
        }
        ("sealed-recovery-preview", [results, key, sha, job, due, action]) => {
            let spec = sealed_result::KeySpec {
                path: PathBuf::from(key),
                sha256: sha.clone(),
            };
            local_recovery::recover(
                Path::new(&a[1]),
                scope,
                Path::new(results),
                job,
                n(due)?,
                action,
                None,
                Some(&spec),
            )
            .await?;
        }
        ("sealed-recovery-apply", [results, key, sha, job, due, action, expected, c])
            if c == "--confirm-worker-exited" =>
        {
            digest(expected)?;
            let spec = sealed_result::KeySpec {
                path: PathBuf::from(key),
                sha256: sha.clone(),
            };
            local_recovery::recover(
                Path::new(&a[1]),
                scope,
                Path::new(results),
                job,
                n(due)?,
                action,
                Some(expected),
                Some(&spec),
            )
            .await?;
        }
        ("result-status", [results, job, due]) => {
            local_recovery::status(
                Path::new(&a[1]),
                scope,
                Path::new(results),
                job,
                n(due)?,
                None,
            )
            .await?;
        }
        ("result-export", [results, job, due, sha, destination, c]) if c == "--confirm-export" => {
            digest(sha)?;
            local_recovery::export(
                Path::new(&a[1]),
                scope,
                Path::new(results),
                job,
                n(due)?,
                sha,
                Path::new(destination),
                None,
            )
            .await?;
        }
        ("recovery-preview", [results, job, due, action]) => {
            local_recovery::recover(
                Path::new(&a[1]),
                scope,
                Path::new(results),
                job,
                n(due)?,
                action,
                None,
                None,
            )
            .await?;
        }
        ("recovery-apply", [results, job, due, action, sha, c])
            if c == "--confirm-worker-exited" =>
        {
            digest(sha)?;
            local_recovery::recover(
                Path::new(&a[1]),
                scope,
                Path::new(results),
                job,
                n(due)?,
                action,
                Some(sha),
                None,
            )
            .await?;
        }
        #[cfg(any(windows, target_os = "linux"))]
        ("notice-init", [confirm]) if confirm == "--confirm-private" => {
            let root = Root::lock(Path::new(&a[1]))?;
            desktop_notice::init(&root, &scope).await?;
        }
        #[cfg(any(windows, target_os = "linux"))]
        ("notice-adopt", [confirm]) if confirm == "--confirm-exclusive-source" => {
            let root = Root::lock(Path::new(&a[1]))?;
            desktop_notice::adopt(&root, &scope).await?;
        }
        #[cfg(any(windows, target_os = "linux"))]
        ("notice-status", []) => {
            let root = Root::lock(Path::new(&a[1]))?;
            desktop_notice::status(&root, &scope).await?;
        }
        #[cfg(any(windows, target_os = "linux"))]
        ("notice-drain", [sha, limit, confirm]) if confirm == "--confirm-notify" => {
            digest(sha)?;
            let limit = n(limit)?;
            let root = Root::lock(Path::new(&a[1]))?;
            #[cfg(windows)]
            let mut sink = windows_notice::WindowsSink::prepare(sha)?;
            #[cfg(target_os = "linux")]
            let mut sink = linux_notice::LinuxSink::prepare(sha)?;
            desktop_notice::drain(&root, &scope, &mut sink, limit).await?;
        }
        #[cfg(any(windows, target_os = "linux"))]
        ("notice-resolve", [sha, resolution, confirm]) if confirm == "--confirm-exclusive" => {
            digest(sha)?;
            let root = Root::lock(Path::new(&a[1]))?;
            desktop_notice::resolve(&root, &scope, sha, resolution).await?;
        }
        #[cfg(any(windows, target_os = "linux"))]
        ("notice-receipts", [after, through, limit]) => {
            let after = optional(after).map(n::<u64>).transpose()?;
            let through = n(through)?;
            let limit = n(limit)?;
            let root = Root::lock(Path::new(&a[1]))?;
            desktop_notice::receipts(&root, &scope, after, through, limit).await?;
        }
        ("jobs", [after, limit]) => {
            let limit = n(limit)?;
            let root = Root::lock(Path::new(&a[1]))?;
            let mut conn = root.connect(false, true).await?;
            let mut s = SqliteCheckpointStore::open(&mut conn)
                .await
                .map_err(error)?;
            output(
                &s.jobs(&scope, optional(after), limit)
                    .await
                    .map_err(error)?,
            )?;
            drop(s);
            conn.close().await?;
        }
        ("job", [id, rev]) => {
            let rev = digest(rev)?;
            let root = Root::lock(Path::new(&a[1]))?;
            let mut conn = root.connect(false, true).await?;
            let mut s = SqliteCheckpointStore::open(&mut conn)
                .await
                .map_err(error)?;
            output(&s.revision(&scope, id, rev).await.map_err(error)?)?;
            drop(s);
            conn.close().await?;
        }
        ("occurrences", [id, after, limit]) => {
            let after = optional(after).map(n::<u64>).transpose()?;
            let limit = n(limit)?;
            let root = Root::lock(Path::new(&a[1]))?;
            let mut conn = root.connect(false, true).await?;
            let mut s = SqliteCheckpointStore::open(&mut conn)
                .await
                .map_err(error)?;
            output(
                &s.occurrences(&scope, id, after, limit)
                    .await
                    .map_err(error)?,
            )?;
            drop(s);
            conn.close().await?;
        }
        ("history", [after, limit]) => {
            let after = n(after)?;
            let limit = n(limit)?;
            let root = Root::lock(Path::new(&a[1]))?;
            let mut conn = root.connect(false, true).await?;
            let mut s = SqliteCheckpointStore::open(&mut conn)
                .await
                .map_err(error)?;
            output(&s.history(&scope, after, limit).await.map_err(error)?)?;
            drop(s);
            conn.close().await?;
        }
        ("occurrence-history", [id, due, after, limit]) => {
            let due = n(due)?;
            let after = n(after)?;
            let limit = n(limit)?;
            let root = Root::lock(Path::new(&a[1]))?;
            let mut conn = root.connect(false, true).await?;
            let mut s = SqliteCheckpointStore::open(&mut conn)
                .await
                .map_err(error)?;
            output(
                &s.occurrence_history(&scope, id, due, after, limit)
                    .await
                    .map_err(error)?,
            )?;
            drop(s);
            conn.close().await?;
        }
        ("attempts", [id, due]) => {
            let due = n(due)?;
            let root = Root::lock(Path::new(&a[1]))?;
            let mut conn = root.connect(false, true).await?;
            let mut s = SqliteCheckpointStore::open(&mut conn)
                .await
                .map_err(error)?;
            output(&s.attempts(&scope, id, due).await.map_err(error)?)?;
            drop(s);
            conn.close().await?;
        }
        _ => return Err(HELP.into()),
    }
    Ok(())
}

/// Bounded metadata projection for a trusted host which has independently
/// resolved the F01 scope. Does not accept prompts, grants, or edit requests.
pub enum ProjectScheduleQuery<'a> {
    Jobs {
        after: Option<&'a str>,
        limit: u32,
    },
    Occurrences {
        job: &'a str,
        after: Option<u64>,
        limit: u32,
    },
    History {
        after: u64,
        limit: u32,
    },
}

#[derive(serde::Serialize)]
#[serde(tag = "kind", content = "page", rename_all = "snake_case")]
pub enum ProjectSchedulePage {
    Jobs(crate::scheduler::durable::sqlite::JobPage),
    Occurrences(
        crate::scheduler::durable::sqlite::HistoryPage<
            crate::scheduler::durable::sqlite::OccurrenceSummary,
        >,
    ),
    History(
        crate::scheduler::durable::sqlite::HistoryPage<
            crate::scheduler::durable::sqlite::GenerationEvent,
        >,
    ),
}

/// Reuse the editor's exact lease, read-only SQLite connection and verified
/// checkpoint projection. This is observation only: the caller holds the
/// F01 catalog lease and must not interpret a page as an execution grant.
pub async fn project_schedule_page(
    path: &Path,
    scope: &Scope,
    query: ProjectScheduleQuery<'_>,
) -> std::result::Result<ProjectSchedulePage, Box<dyn std::error::Error>> {
    if scope.project.is_none() || scope.conversation.is_some() {
        return Err("standalone project scope required".into());
    }
    let limit = match &query {
        ProjectScheduleQuery::Jobs { limit, .. }
        | ProjectScheduleQuery::Occurrences { limit, .. }
        | ProjectScheduleQuery::History { limit, .. } => *limit,
    };
    if !(1..=64).contains(&limit) {
        return Err("invalid schedule page size".into());
    }
    let root = Root::lock_existing(path)?;
    let mut conn = root.connect(false, true).await?;
    let result = async {
        let mut store = SqliteCheckpointStore::open(&mut conn)
            .await
            .map_err(error)?;
        let page = match query {
            ProjectScheduleQuery::Jobs { after, limit } => {
                ProjectSchedulePage::Jobs(store.jobs(scope, after, limit).await.map_err(error)?)
            }
            ProjectScheduleQuery::Occurrences { job, after, limit } => {
                ProjectSchedulePage::Occurrences(
                    store
                        .occurrences(scope, job, after, limit)
                        .await
                        .map_err(error)?,
                )
            }
            ProjectScheduleQuery::History { after, limit } => ProjectSchedulePage::History(
                store.history(scope, after, limit).await.map_err(error)?,
            ),
        };
        Ok::<_, Box<dyn std::error::Error>>(page)
    }
    .await;
    conn.close().await?;
    result
}
