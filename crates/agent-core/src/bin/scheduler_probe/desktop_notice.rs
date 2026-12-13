//! One fixed journal and cooperative scheduler-root lock for Windows/Linux.
//! No product database, physical source authentication or guarantee of display.
use super::{PathBuf, Result, Root, Scope, error, optional_file, output, private_file};
use crate::scheduler::durable::sqlite::notice_source::{Mode, SourceLease};
use crate::scheduler::{
    durable::sqlite::{
        DeliveryJournal, DeliveryResolution, DrainStop, MAX_DRAIN_STEPS, NoticeBatch, NoticeSink,
        SqliteCheckpointStore,
    },
    presentation::Notice,
};
use sqlx::{
    Connection, SqliteConnection,
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqliteSynchronous},
};
use std::{fs::OpenOptions, time::Duration};
const NAME: &str = "scheduler-notice.sqlite3";
pub(super) fn message(batch: &NoticeBatch) -> Option<String> {
    if batch.records.is_empty()
        || batch.records.len() > 96
        || batch.scanned_through > batch.through_generation
    {
        return None;
    }
    let mut counts = [0_u64; 6];
    for r in &batch.records {
        if r.count == 0 || r.generation > batch.scanned_through {
            return None;
        }
        let i = match r.notice {
            Notice::Completed => 0,
            Notice::Failed => 1,
            Notice::Skipped => 2,
            Notice::Expired => 3,
            Notice::Cancelled => 4,
            Notice::NeedsReview => 5,
        };
        counts[i] = counts[i].checked_add(r.count)?;
    }
    let body = [
        "Completed",
        "Failed",
        "Skipped",
        "Expired",
        "Cancelled",
        "Needs review",
    ]
    .into_iter()
    .zip(counts)
    .filter(|(_, n)| *n > 0)
    .map(|(label, n)| format!("{label}: {n}"))
    .collect::<Vec<_>>()
    .join("\n");
    if body.is_empty() || body.len() > 256 {
        return None;
    }
    Some(body)
}

fn check_paths(root: &Root) -> Result<PathBuf> {
    let p = root.path.join(NAME);
    for suffix in ["-wal", "-shm", "-journal"] {
        optional_file(&root.path.join(format!("{NAME}{suffix}")))?;
    }
    Ok(p)
}
async fn journal(root: &Root, install: bool) -> Result<SqliteConnection> {
    let p = check_paths(root)?;
    if install {
        for suffix in ["-wal", "-shm", "-journal"] {
            if root.path.join(format!("{NAME}{suffix}")).exists() {
                return Err("unexpected notice sidecar".into());
            }
        }
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        opts.open(&p)?.sync_all()?;
    }
    private_file(&p)?;
    let options = SqliteConnectOptions::new()
        .filename(p)
        .create_if_missing(false)
        .foreign_keys(true)
        .journal_mode(SqliteJournalMode::Delete)
        .synchronous(SqliteSynchronous::Full)
        .busy_timeout(Duration::from_secs(2));
    Ok(SqliteConnection::connect_with(&options).await?)
}
// Fixed journal inside scheduler root; uses same cooperative Root lock
// as editor and service. Source generation anchors reject mismatch. No
// physical file ID proof, clone detection or protection of hostile local writers.
pub(super) async fn init(root: &Root, scope: &Scope) -> Result<()> {
    let _source_lease =
        SourceLease::acquire(&root.path, &root.path.join(NAME), Mode::Bind).map_err(error)?;
    let mut source = root.connect(false, true).await?;
    let mut store = SqliteCheckpointStore::open(&mut source)
        .await
        .map_err(error)?;
    let mut conn = journal(root, true).await?;
    DeliveryJournal::install(&mut conn, &mut store, scope)
        .await
        .map_err(error)?;
    drop(store);
    source.close().await?;
    conn.close().await?;
    output(&serde_json::json!({"initialized":true,"historical_notices_submitted":false}))
}
/// Existing journals created before ADR-104 require explicit exclusive
/// adoption. Validate history and pending state before establishing binding.
/// No cursor reset and no retry of old deliveries.
pub(super) async fn adopt(root: &Root, scope: &Scope) -> Result<()> {
    let mut source = root.connect(false, true).await?;
    let mut store = SqliteCheckpointStore::open(&mut source)
        .await
        .map_err(error)?;
    let mut conn = journal(root, false).await?;
    let mut j = DeliveryJournal::open(&mut conn).await.map_err(error)?;
    let r = j.inspect(&mut store, scope).await.map_err(error)?;
    let _source_lease =
        SourceLease::acquire(&root.path, &root.path.join(NAME), Mode::Bind).map_err(error)?;
    output(
        &serde_json::json!({"adopted":true,"cursor":r.committed_cursor,"pending":r.pending.is_some(),"replayed":false}),
    )
}
pub(super) async fn ensure_initialized(root: &Root, scope: &Scope) -> Result<()> {
    let _source_lease =
        SourceLease::acquire(&root.path, &root.path.join(NAME), Mode::Existing).map_err(error)?;
    let mut source = root.connect(false, true).await?;
    let mut store = SqliteCheckpointStore::open(&mut source)
        .await
        .map_err(error)?;
    let mut conn = journal(root, false).await?;
    let mut j = DeliveryJournal::open(&mut conn).await.map_err(error)?;
    let r = j.inspect(&mut store, scope).await.map_err(error)?;
    if r.pending.is_some() {
        return Err("pending notice requires review".into());
    }
    Ok(())
}
pub(super) async fn status(root: &Root, scope: &Scope) -> Result<()> {
    let _source_lease =
        SourceLease::acquire(&root.path, &root.path.join(NAME), Mode::Existing).map_err(error)?;
    let mut source = root.connect(false, true).await?;
    let mut store = SqliteCheckpointStore::open(&mut source)
        .await
        .map_err(error)?;
    let mut conn = journal(root, false).await?;
    let mut j = DeliveryJournal::open(&mut conn).await.map_err(error)?;
    let r = j.inspect(&mut store, scope).await.map_err(error)?;
    output(
        &serde_json::json!({"origin":r.origin_generation,"cursor":r.committed_cursor,"source":r.source_generation,
        "review_sha256":r.pending.map(|p|hex(&p.review_digest)),"display_verified":false}),
    )
}
fn hex(b: &[u8]) -> String {
    b.iter().map(|n| format!("{n:02x}")).collect()
}
pub(super) async fn resolve(
    root: &Root,
    scope: &Scope,
    expected: &str,
    resolution: &str,
) -> Result<()> {
    let _source_lease =
        SourceLease::acquire(&root.path, &root.path.join(NAME), Mode::Existing).map_err(error)?;
    let resolution = match resolution {
        "accepted" => DeliveryResolution::ConfirmAccepted,
        "discard" => DeliveryResolution::DiscardUncertain,
        _ => return Err("invalid notice resolution".into()),
    };
    let mut source = root.connect(false, true).await?;
    let mut store = SqliteCheckpointStore::open(&mut source)
        .await
        .map_err(error)?;
    let mut conn = journal(root, false).await?;
    let mut j = DeliveryJournal::open(&mut conn).await.map_err(error)?;
    let r = j
        .inspect(&mut store, scope)
        .await
        .map_err(error)?
        .pending
        .ok_or("no pending notice")?;
    if hex(&r.review_digest) != expected {
        return Err("stale notice review".into());
    }
    let state = j
        .resolve(&mut store, scope, &r, resolution, true)
        .await
        .map_err(error)?;
    output(&serde_json::json!({"state":format!("{state:?}"),"replayed":false}))
}
pub(super) async fn drain(
    root: &Root,
    scope: &Scope,
    sink: &mut impl NoticeSink,
    limit: u32,
) -> Result<()> {
    let _source_lease =
        SourceLease::acquire(&root.path, &root.path.join(NAME), Mode::Existing).map_err(error)?;
    if !(1..=MAX_DRAIN_STEPS).contains(&limit) {
        return Err("notice drain bound".into());
    }
    let mut source = root.connect(false, true).await?;
    let mut store = SqliteCheckpointStore::open(&mut source)
        .await
        .map_err(error)?;
    let mut conn = journal(root, false).await?;
    let mut j = DeliveryJournal::open(&mut conn).await.map_err(error)?;
    let r = j
        .drain(&mut store, scope, sink, limit, || false)
        .await
        .map_err(error)?;
    let review = match &r.stop {
        DrainStop::NeedsReview(p) => Some(hex(&p.review_digest)),
        _ => None,
    };
    output(
        &serde_json::json!({"notice_through":r.through_generation,"batches":r.advanced_batches,
        "stop":match &r.stop{DrainStop::CaughtUp=>"caught_up",DrainStop::Limit=>"limit",DrainStop::Cancelled=>"cancelled",
            DrainStop::NoEffect=>"no_effect",DrainStop::NeedsReview(_)=>"needs_review"},"review_sha256":review,"display_verified":false}),
    )?;
    // No unattended model work after unresolved delivery. Operator may
    // drain a bounded backlog explicitly or resume with a reviewed journal.
    if !matches!(r.stop, DrainStop::CaughtUp) {
        return Err("notice consumer stopped; review status".into());
    }
    Ok(())
}

pub(super) async fn receipts(
    root: &Root,
    scope: &Scope,
    after: Option<u64>,
    through: u64,
    limit: u32,
) -> Result<()> {
    let _source_lease =
        SourceLease::acquire(&root.path, &root.path.join(NAME), Mode::Existing).map_err(error)?;
    if !(1..=32).contains(&limit) {
        return Err("receipt page limit".into());
    }
    let mut source = root.connect(false, true).await?;
    let mut store = SqliteCheckpointStore::open(&mut source)
        .await
        .map_err(error)?;
    let mut conn = journal(root, false).await?;
    let mut j = DeliveryJournal::open(&mut conn).await.map_err(error)?;
    let page = j
        .receipt_page(&mut store, scope, after, through, limit)
        .await
        .map_err(error)?;
    let records=page.records.iter().map(|r|serde_json::json!({"start":r.start_generation,"end":r.end_generation,
        "state":format!("{:?}",r.status),"groups":r.groups,"transitions":r.transitions,"digest":hex(&r.batch_digest)})).collect::<Vec<_>>();
    output(
        &serde_json::json!({"through":page.through_generation,"records":records,"next":page.next,"display_verified":false}),
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::scheduler::durable::sqlite::NoticeCount;
    #[test]
    fn generic_batch_bounds_and_aggregation() {
        let mut b = NoticeBatch {
            through_generation: 3,
            scanned_through: 3,
            records: vec![
                NoticeCount {
                    generation: 2,
                    notice: Notice::Completed,
                    count: 1,
                },
                NoticeCount {
                    generation: 3,
                    notice: Notice::Completed,
                    count: 2,
                },
                NoticeCount {
                    generation: 3,
                    notice: Notice::NeedsReview,
                    count: 1,
                },
            ],
        };
        assert_eq!(
            message(&b).as_deref(),
            Some("Completed: 3\nNeeds review: 1")
        );
        b.records[0].generation = 4;
        assert!(message(&b).is_none());
        b.records[0].generation = 2;
        b.records[0].count = 0;
        assert!(message(&b).is_none());
        b.records[0].count = u64::MAX;
        assert!(message(&b).is_none());
    }
}
