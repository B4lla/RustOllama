//! Offline SQLite backup inventory derived from the checked-in migrations.
//! No payload, vault, keys, CAS enumeration or permission to create a backup.
use crate::{CasInventory, Result, StoreError};
use sqlx::SqliteConnection;

// Schema versions 1–12 are additive. Treat unrecognized objects/columns as
// unknown inventory, not as empty or safe data. Names are compile-time values;
// no user- or database-supplied identifier is interpolated into a query.
struct TableSpec {
    since: i64,
    name: &'static str,
    columns: &'static [&'static str],
}
const TABLES: &[TableSpec] = &[
    TableSpec {
        since: 1,
        name: "scope",
        columns: &["kind", "id", "parent_kind", "parent_id"],
    },
    TableSpec {
        since: 1,
        name: "setting",
        columns: &["scope_kind", "scope_id", "key", "value"],
    },
    TableSpec {
        since: 1,
        name: "run",
        columns: &[
            "owner_id",
            "run_id",
            "correlation_id",
            "created_ms",
            "last_ms",
            "last_seq",
            "state",
        ],
    },
    TableSpec {
        since: 1,
        name: "run_event",
        columns: &[
            "owner_id",
            "run_id",
            "seq",
            "timestamp_ms",
            "version_major",
            "version_minor",
            "origin",
            "state",
        ],
    },
    TableSpec {
        since: 2,
        name: "product_preference",
        columns: &["singleton", "autostart_requested"],
    },
    TableSpec {
        since: 2,
        name: "event_cursor",
        columns: &["owner_id", "run_id", "client_id", "last_seq"],
    },
    TableSpec {
        since: 3,
        name: "local_owner",
        columns: &["singleton", "linux_uid", "owner_id"],
    },
    TableSpec {
        since: 4,
        name: "replay_grant",
        columns: &["owner_id", "run_id", "client_id", "revoked"],
    },
    TableSpec {
        since: 5,
        name: "maintenance_job",
        columns: &[
            "job_id",
            "kind",
            "state",
            "created_ms",
            "updated_ms",
            "started_ms",
        ],
    },
    TableSpec {
        since: 6,
        name: "conversation",
        columns: &["owner_id", "conversation_id", "created_ms", "deleted_ms"],
    },
    TableSpec {
        since: 6,
        name: "conversation_message",
        columns: &[
            "owner_id",
            "conversation_id",
            "seq",
            "message_id",
            "role",
            "body",
            "created_ms",
        ],
    },
    TableSpec {
        since: 7,
        name: "conversation_session",
        columns: &[
            "owner_id",
            "session_id",
            "conversation_id",
            "created_ms",
            "closed_ms",
        ],
    },
    TableSpec {
        since: 8,
        name: "owner_workspace",
        columns: &["owner_id", "workspace_id", "retired"],
    },
    TableSpec {
        since: 8,
        name: "owner_project",
        columns: &["owner_id", "project_id", "workspace_id", "retired"],
    },
    TableSpec {
        since: 8,
        name: "conversation_project",
        columns: &["owner_id", "conversation_id", "project_id"],
    },
    TableSpec {
        since: 9,
        name: "run_session",
        columns: &["owner_id", "run_id", "session_id"],
    },
    TableSpec {
        since: 10,
        name: "owner_preference",
        columns: &["owner_id", "scope_kind", "scope_id", "key", "value"],
    },
    TableSpec {
        since: 11,
        name: "maintenance_history",
        columns: &[
            "job_id",
            "seq",
            "source",
            "state",
            "recorded_ms",
            "started_ms",
        ],
    },
    TableSpec {
        since: 12,
        name: "maintenance_window",
        columns: &["job_id", "not_before_ms", "expires_ms"],
    },
    TableSpec { since: 14, name: "cas_blob", columns: &["hash", "bytes", "committed_ms"] },
    TableSpec { since: 14, name: "cas_ref", columns: &["owner_id", "scope_kind", "scope_id", "namespace", "object_id", "blob_hash", "created_ms", "deleted_ms", "pinned"] },
    TableSpec { since: 14, name: "cas_lease", columns: &["owner_id", "scope_kind", "scope_id", "namespace", "object_id", "lease_id", "acquired_ms", "expires_ms", "released_ms"] },
];
// Only objects with non-NULL SQL appear here. SQLite-owned autoindexes have
// NULL SQL and are excluded; their semantics are not authenticated by this check.
const OBJECTS: &[(i64, &str, &str)] = &[
    (1, "table", "scope"),
    (1, "table", "setting"),
    (1, "table", "run"),
    (1, "table", "run_event"),
    (1, "index", "active_runs"),
    (2, "table", "product_preference"),
    (2, "table", "event_cursor"),
    (3, "table", "local_owner"),
    (4, "table", "replay_grant"),
    (5, "table", "maintenance_job"),
    (5, "index", "maintenance_single_active"),
    (6, "table", "conversation"),
    (6, "table", "conversation_message"),
    (6, "trigger", "message_live_conversation"),
    (6, "trigger", "conversation_tombstone"),
    (6, "trigger", "conversation_no_resurrection"),
    (6, "trigger", "conversation_no_delete"),
    (7, "table", "conversation_session"),
    (7, "index", "conversation_session_chat"),
    (7, "trigger", "session_live_chat"),
    (7, "trigger", "session_close_only"),
    (7, "trigger", "session_no_delete"),
    (7, "trigger", "conversation_open_session_guard"),
    (7, "trigger", "conversation_session_time_guard"),
    (8, "table", "owner_workspace"),
    (8, "table", "owner_project"),
    (8, "index", "owner_project_parent"),
    (8, "table", "conversation_project"),
    (8, "index", "conversation_project_parent"),
    (8, "trigger", "workspace_new_live"),
    (8, "trigger", "project_new_live"),
    (8, "trigger", "workspace_retire_only"),
    (8, "trigger", "project_retire_only"),
    (8, "trigger", "project_bind_live"),
    (8, "trigger", "owner_workspace_no_delete"),
    (8, "trigger", "owner_project_no_delete"),
    (8, "trigger", "conversation_project_no_delete"),
    (8, "trigger", "conversation_project_no_update"),
    (9, "table", "run_session"),
    (9, "index", "run_session_parent"),
    (9, "trigger", "run_session_birth"),
    (9, "trigger", "run_session_no_update"),
    (9, "trigger", "run_session_no_delete"),
    (9, "trigger", "session_run_close_guard"),
    (10, "view", "owner_preference_scope"),
    (10, "table", "owner_preference"),
    (10, "trigger", "owner_preference_insert_guard"),
    (10, "trigger", "owner_preference_update_guard"),
    (11, "table", "maintenance_history"),
    (11, "trigger", "maintenance_job_insert_guard"),
    (11, "trigger", "maintenance_job_record_insert"),
    (11, "trigger", "maintenance_job_transition_guard"),
    (11, "trigger", "maintenance_job_record_update"),
    (11, "trigger", "maintenance_job_delete_guard"),
    (11, "trigger", "maintenance_history_update_guard"),
    (11, "trigger", "maintenance_history_delete_guard"),
    (11, "view", "maintenance_history_invalid"),
    (12, "table", "maintenance_window"),
    (12, "index", "maintenance_window_start"),
    (12, "index", "maintenance_window_expiry"),
    (12, "trigger", "maintenance_window_birth"),
    (12, "trigger", "maintenance_window_no_update"),
    (12, "trigger", "maintenance_window_no_delete"),
    (12, "trigger", "maintenance_window_claim_guard"),
    (13, "trigger", "maintenance_cancel_reason_guard"),
    (14, "table", "cas_blob"),
    (14, "table", "cas_ref"),
    (14, "index", "cas_ref_blob"),
    (14, "table", "cas_lease"),
    (14, "index", "cas_lease_active"),
    (14, "trigger", "cas_blob_birth"),
    (14, "trigger", "cas_blob_no_update"),
    (14, "trigger", "cas_blob_no_delete"),
    (14, "trigger", "cas_ref_birth"),
    (14, "trigger", "cas_ref_transition"),
    (14, "trigger", "cas_ref_no_delete"),
    (14, "trigger", "cas_lease_birth"),
    (14, "trigger", "cas_lease_release"),
    (14, "trigger", "cas_lease_no_delete"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BackupTableCount {
    pub table: &'static str,
    pub rows: u64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupPreflight {
    pub sqlite_schema: i64,
    /// Allocated logical SQLite pages, not snapshot, ciphertext or disk usage.
    pub sqlite_allocated_bytes: u64,
    pub tables: Vec<BackupTableCount>,
    pub cas: CasInventory,
    pub fixture_blocked: bool,
}
impl BackupPreflight {
    pub fn backup_authorized(&self) -> bool {
        false
    }
}

pub(crate) async fn verify_inventory(conn: &mut SqliteConnection, version: i64) -> Result<()> {
    if !(1..=crate::storage::SCHEMA).contains(&version) {
        return Err(StoreError::UnsupportedSchema(version));
    }
    let mut expected: Vec<_> = OBJECTS
        .iter()
        .filter(|(since, _, _)| *since <= version)
        .map(|(_, kind, name)| (*kind, *name))
        .collect();
    expected.sort_unstable();
    let actual: Vec<(String, String)> = sqlx::query_as(
        "SELECT type,name FROM sqlite_schema WHERE sql IS NOT NULL ORDER BY type,name LIMIT ?",
    )
    .bind((expected.len() + 1) as i64)
    .fetch_all(&mut *conn)
    .await?;
    if actual.len() != expected.len()
        || !actual
            .iter()
            .zip(expected)
            .all(|((kind, name), (ek, en))| kind.as_str() == ek && name.as_str() == en)
    {
        return Err(StoreError::BackupInventoryUnavailable);
    }
    for table in TABLES.iter().filter(|t| t.since <= version) {
        let mut expected_columns = table.columns.to_vec();
        if version >= 13 && table.name == "maintenance_job" { expected_columns.push("cancel_reason"); }
        // xinfo also reports generated/hidden columns; unknown columns fail closed.
        let cols: Vec<String> =
            sqlx::query_scalar("SELECT name FROM pragma_table_xinfo(?) ORDER BY cid LIMIT ?")
                .bind(table.name)
                .bind((expected_columns.len() + 1) as i64)
                .fetch_all(&mut *conn)
                .await?;
        if !cols
            .iter()
            .map(String::as_str)
            .eq(expected_columns.iter().copied())
        {
            return Err(StoreError::BackupInventoryUnavailable);
        }
    }
    Ok(())
}

pub(crate) async fn inventory(
    conn: &mut SqliteConnection,
    version: i64,
) -> Result<BackupPreflight> {
    verify_inventory(conn, version).await?;
    let pages: i64 = sqlx::query_scalar("PRAGMA page_count")
        .fetch_one(&mut *conn)
        .await?;
    let page_size: i64 = sqlx::query_scalar("PRAGMA page_size")
        .fetch_one(&mut *conn)
        .await?;
    let bytes = u64::try_from(pages)
        .ok()
        .zip(u64::try_from(page_size).ok())
        .and_then(|(count, size)| count.checked_mul(size))
        .filter(|n| *n != 0)
        .ok_or(StoreError::Integrity)?;
    let mut tables = Vec::new();
    for table in TABLES.iter().filter(|t| t.since <= version) {
        let query = format!("SELECT count(*) FROM {}", table.name);
        let count: i64 = sqlx::query_scalar(&query).fetch_one(&mut *conn).await?;
        tables.push(BackupTableCount {
            table: table.name,
            rows: u64::try_from(count).map_err(|_| StoreError::Integrity)?,
        });
    }
    // Same guards as the actual unencrypted fixture snapshot. A retained
    // tombstone is a row even when all message payloads have been removed.
    let fixture_blocked = tables.iter().any(|t| {
        t.rows != 0
            && matches!(
                t.table,
                "conversation" | "owner_workspace" | "owner_preference" | "maintenance_window"
                    | "cas_blob" | "cas_ref" | "cas_lease"
            )
    });
    Ok(BackupPreflight {
        sqlite_schema: version,
        sqlite_allocated_bytes: bytes,
        tables,
        cas: CasInventory::Unknown,
        fixture_blocked,
    })
}
