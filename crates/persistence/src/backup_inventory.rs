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
    TableSpec { since: 15, name: "model_revision", columns: &["owner_id", "model_id", "revision_no", "created_ms", "scope_kind", "scope_id", "namespace", "manifest_ref", "manifest_hash"] },
    TableSpec { since: 15, name: "model_tag_revision", columns: &["owner_id", "tag", "version", "model_id", "revision_no", "recorded_ms"] },
    TableSpec { since: 15, name: "workspace_revision", columns: &["owner_id", "workspace_id", "revision_id", "epoch", "seq", "parent_id", "created_ms", "scope_kind", "namespace", "manifest_ref", "manifest_hash"] },
    TableSpec { since: 16, name: "scheduled_job", columns: &["owner_id", "job_id", "scope_kind", "scope_id", "created_ms", "paused", "deleted_ms"] },
    TableSpec { since: 16, name: "scheduled_job_revision", columns: &["owner_id", "job_id", "revision_no", "scope_kind", "scope_id", "created_ms", "schedule_kind", "tzid", "rrule", "missed", "policy_hash", "prompt_namespace", "prompt_ref", "prompt_hash", "snapshot_namespace", "snapshot_ref", "snapshot_hash", "target_kind", "model_ref", "account_ref", "time_budget_ms", "token_budget", "max_attempts"] },
    TableSpec { since: 16, name: "scheduled_grant_ref", columns: &["owner_id", "job_id", "revision_no", "grant_ref", "recorded_ms", "expires_ms"] },
    TableSpec { since: 16, name: "scheduled_occurrence", columns: &["owner_id", "job_id", "due_ms", "revision_no", "idempotency_key", "created_ms", "latest_start_ms", "expires_ms", "closed_ms", "close_reason"] },
    TableSpec { since: 16, name: "scheduled_attempt", columns: &["owner_id", "job_id", "due_ms", "attempt_no", "attempt_id", "worker_id", "state", "created_ms", "updated_ms", "lease_until_ms", "released_ms"] },
    TableSpec { since: 17, name: "question_request", columns: &["owner_id", "question_id", "run_id", "session_id", "provider_request_id", "workspace_revision_hash", "scope_kind", "namespace", "spec_ref", "spec_hash", "created_ms", "expires_ms", "updated_ms", "state"] },
    TableSpec { since: 17, name: "question_blocker", columns: &["owner_id", "question_id", "task_id"] },
    TableSpec { since: 17, name: "question_answer", columns: &["owner_id", "question_id", "session_id", "version", "idempotency_key", "scope_kind", "namespace", "answer_ref", "answer_hash", "answered_ms", "complete"] },
    TableSpec { since: 18, name: "tool_policy_revision", columns: &["owner_id", "scope_kind", "scope_id", "revision_no", "policy_hash", "created_ms"] },
    TableSpec { since: 18, name: "tool_policy_rule", columns: &["owner_id", "scope_kind", "scope_id", "revision_no", "rule_id", "action", "decision", "target_hash"] },
    TableSpec { since: 18, name: "tool_policy_seal", columns: &["owner_id", "scope_kind", "scope_id", "revision_no", "sealed_ms"] },
    TableSpec { since: 18, name: "tool_call_intent", columns: &["owner_id", "call_id", "run_id", "session_id", "idempotency_key", "tool_id", "action", "schema_hash", "args_hash", "target_hash", "effective_policy_hash", "workspace_revision_hash", "account_epoch", "created_ms", "deadline_ms"] },
    TableSpec { since: 18, name: "tool_approval", columns: &["owner_id", "approval_id", "call_id", "actor_ref", "decision", "issued_ms", "expires_ms"] },
    TableSpec { since: 18, name: "tool_call_event", columns: &["owner_id", "call_id", "seq", "state", "recorded_ms", "approval_id", "evidence_hash"] },
    TableSpec { since: 19, name: "context_revision", columns: &["owner_id", "session_id", "revision_no", "parent_no", "snapshot_hash", "model_hash", "tokenizer_hash", "template_tools_hash", "window_tokens", "output_reserve", "margin", "created_ms"] },
    TableSpec { since: 19, name: "context_item", columns: &["owner_id", "session_id", "item_id", "origin_ref", "category", "scope_kind", "namespace", "content_ref", "content_hash", "bytes", "created_ms", "confidentiality", "critical"] },
    TableSpec { since: 19, name: "context_summary_source", columns: &["owner_id", "session_id", "summary_id", "ordinal", "source_id"] },
    TableSpec { since: 19, name: "context_revision_item", columns: &["owner_id", "session_id", "revision_no", "ordinal", "item_id", "pinned", "token_count", "token_kind"] },
    TableSpec { since: 19, name: "context_receipt", columns: &["owner_id", "session_id", "revision_no", "prompt_hash", "total_tokens", "observation", "evidence_ref", "sealed_ms"] },
    TableSpec { since: 19, name: "context_compaction", columns: &["owner_id", "session_id", "after_no", "before_no", "idempotency_key", "kind", "review_ref", "recorded_ms"] },
    TableSpec { since: 20, name: "attachment_record", columns: &["owner_id", "scope_kind", "scope_id", "attachment_id", "namespace", "object_ref", "content_hash", "bytes", "media_kind", "created_ms", "revoked_ms"] },
    TableSpec { since: 20, name: "attachment_derivative", columns: &["owner_id", "scope_kind", "scope_id", "attachment_id", "derivative_id", "kind", "namespace", "object_ref", "content_hash", "extractor_hash", "created_ms"] },
    TableSpec { since: 20, name: "retrieval_source_revision", columns: &["owner_id", "scope_kind", "scope_id", "source_id", "revision_no", "attachment_id", "derivative_id", "source_hash", "workspace_revision_hash", "bytes", "created_ms"] },
    TableSpec { since: 20, name: "retrieval_chunk", columns: &["owner_id", "scope_kind", "scope_id", "source_id", "revision_no", "ordinal", "start_byte", "end_byte", "start_line", "end_line", "chunk_hash"] },
    TableSpec { since: 20, name: "retrieval_source_seal", columns: &["owner_id", "scope_kind", "scope_id", "source_id", "revision_no", "sealed_ms", "chunk_count"] },
    TableSpec { since: 21, name: "extension_installation", columns: &["owner_id", "scope_kind", "scope_id", "installation_id", "kind", "origin_ref", "created_ms", "retired_ms"] },
    TableSpec { since: 21, name: "extension_revision", columns: &["owner_id", "installation_id", "scope_kind", "scope_id", "revision_no", "version_label", "namespace", "manifest_ref", "manifest_hash", "permissions_hash", "review_ref", "reviewed_ms"] },
    TableSpec { since: 21, name: "extension_activation", columns: &["owner_id", "installation_id", "version_no", "revision_no", "recorded_ms"] },
    TableSpec { since: 21, name: "connector_account", columns: &["owner_id", "installation_id", "account_id", "epoch", "environment", "credential_ref", "bound_ms", "revoked_ms"] },
    TableSpec { since: 21, name: "connector_catalog_revision", columns: &["owner_id", "installation_id", "account_id", "epoch", "catalog_no", "installation_revision", "catalog_hash", "observed_ms", "expires_ms"] },
    TableSpec { since: 21, name: "connector_tool", columns: &["owner_id", "installation_id", "account_id", "epoch", "catalog_no", "tool_id", "schema_hash", "action"] },
    TableSpec { since: 21, name: "connector_catalog_seal", columns: &["owner_id", "installation_id", "account_id", "epoch", "catalog_no", "sealed_ms"] },
    TableSpec { since: 21, name: "tool_exposure_revision", columns: &["owner_id", "scope_kind", "scope_id", "installation_id", "account_id", "epoch", "catalog_no", "tool_id", "version_no", "mode", "recorded_ms"] },
    TableSpec { since: 21, name: "skill_selection_revision", columns: &["owner_id", "scope_kind", "scope_id", "installation_id", "version_no", "revision_no", "mode", "recorded_ms"] },
    TableSpec { since: 22, name: "provider_account_epoch", columns: &["owner_id", "account_id", "epoch", "provider", "billing_kind", "credential_ref", "bound_ms", "revoked_ms"] },
    TableSpec { since: 22, name: "provider_capability_revision", columns: &["owner_id", "account_id", "epoch", "revision_no", "adapter_version", "capability_hash", "observed_ms", "expires_ms"] },
    TableSpec { since: 22, name: "provider_session_binding", columns: &["owner_id", "session_id", "account_id", "epoch", "thread_ref", "capability_revision", "created_ms"] },
    TableSpec { since: 22, name: "provider_turn_binding", columns: &["owner_id", "run_id", "session_id", "turn_ref", "created_ms"] },
    TableSpec { since: 22, name: "provider_usage_receipt", columns: &["owner_id", "run_id", "seq", "metric", "value", "observation", "evidence_ref", "recorded_ms"] },
    TableSpec { since: 23, name: "node_identity_epoch", columns: &["owner_id", "node_id", "epoch", "spki_hash", "review_ref", "paired_ms", "expires_ms", "revoked_ms"] },
    TableSpec { since: 23, name: "node_inventory_revision", columns: &["owner_id", "node_id", "epoch", "revision_no", "boot_id", "inventory_hash", "observed_ms"] },
    TableSpec { since: 23, name: "node_memory_domain", columns: &["owner_id", "node_id", "epoch", "revision_no", "domain_id", "kind", "installed_bytes", "available_bytes", "reservable_bytes", "observation"] },
    TableSpec { since: 23, name: "node_device", columns: &["owner_id", "node_id", "epoch", "revision_no", "device_id", "domain_id", "kind", "capability_hash"] },
    TableSpec { since: 23, name: "node_inventory_seal", columns: &["owner_id", "node_id", "epoch", "revision_no", "sealed_ms"] },
    TableSpec { since: 23, name: "resource_lease", columns: &["owner_id", "lease_id", "node_id", "epoch", "inventory_no", "domain_id", "work_ref", "kind", "bytes", "acquired_ms", "expires_ms", "released_ms", "release_evidence"] },
    TableSpec { since: 24, name: "delegation_budget", columns: &["owner_id", "run_id", "session_id", "workspace_id", "revision_id", "max_tasks", "max_parallel", "token_budget", "created_ms", "deadline_ms", "policy_hash"] },
    TableSpec { since: 24, name: "delegated_task", columns: &["owner_id", "run_id", "task_id", "ordinal", "idempotency_key", "agent_ref", "spec_hash", "model_selector_hash", "grants_hash", "access", "tokens", "created_ms", "deadline_ms"] },
    TableSpec { since: 24, name: "delegated_dependency", columns: &["owner_id", "run_id", "task_id", "depends_on"] },
    TableSpec { since: 24, name: "delegated_task_seal", columns: &["owner_id", "run_id", "task_id", "sealed_ms"] },
    TableSpec { since: 24, name: "delegated_attempt", columns: &["owner_id", "run_id", "task_id", "attempt_id", "lease_id", "reserved_ms"] },
    TableSpec { since: 24, name: "delegated_event", columns: &["owner_id", "run_id", "task_id", "seq", "state", "recorded_ms", "evidence_hash"] },
    TableSpec { since: 24, name: "delegated_result", columns: &["owner_id", "run_id", "task_id", "session_id", "scope_kind", "namespace", "result_ref", "result_hash", "model_hash", "patch_hash", "tokens", "recorded_ms"] },
    TableSpec { since: 24, name: "memory_consent_revision", columns: &["owner_id", "project_id", "revision_no", "enabled", "actor_ref", "recorded_ms"] },
    TableSpec { since: 24, name: "project_memory_revision", columns: &["owner_id", "project_id", "memory_id", "revision_no", "consent_no", "kind", "scope_kind", "namespace", "content_ref", "content_hash", "evidence_ref", "pinned", "recorded_ms", "expires_ms", "deleted"] },
    TableSpec { since: 25, name: "project_root_revision", columns: &["owner_id", "project_id", "root_id", "revision_no", "root_identity_hash", "policy_hash", "review_ref", "recorded_ms", "retired"] },
    TableSpec { since: 25, name: "workspace_delta", columns: &["owner_id", "workspace_id", "delta_id", "base_revision", "target_revision", "scope_kind", "namespace", "manifest_ref", "manifest_hash", "created_ms"] },
    TableSpec { since: 25, name: "workspace_snapshot_lease", columns: &["owner_id", "snapshot_id", "workspace_id", "revision_id", "node_id", "epoch", "work_ref", "policy_hash", "bytes", "acquired_ms", "expires_ms", "released_ms", "release_evidence"] },
    TableSpec { since: 25, name: "workspace_transfer_receipt", columns: &["owner_id", "snapshot_id", "receipt_id", "manifest_hash", "bytes_received", "status", "evidence_hash", "recorded_ms"] },
    TableSpec { since: 25, name: "patch_bundle", columns: &["owner_id", "workspace_id", "patch_id", "snapshot_id", "base_revision", "scope_kind", "namespace", "patch_ref", "patch_hash", "precondition_hash", "postcondition_hash", "evidence_hash", "created_ms"] },
    TableSpec { since: 25, name: "patch_review", columns: &["owner_id", "workspace_id", "patch_id", "review_id", "actor_ref", "decision", "review_hash", "recorded_ms"] },
    TableSpec { since: 25, name: "patch_apply_intent", columns: &["owner_id", "workspace_id", "patch_id", "call_id", "idempotency_key", "expected_revision", "recorded_ms"] },
    TableSpec { since: 25, name: "patch_apply_receipt", columns: &["owner_id", "workspace_id", "patch_id", "status", "result_revision", "evidence_hash", "recorded_ms"] },
    TableSpec { since: 26, name: "test_profile_revision", columns: &["owner_id", "project_id", "profile_id", "revision_no", "scope_kind", "namespace", "profile_ref", "profile_hash", "policy_hash", "review_ref", "os", "arch", "timeout_ms", "recorded_ms"] },
    TableSpec { since: 26, name: "test_job", columns: &["owner_id", "job_id", "project_id", "profile_id", "profile_revision", "workspace_id", "revision_id", "idempotency_key", "created_ms", "deadline_ms"] },
    TableSpec { since: 26, name: "test_job_attempt", columns: &["owner_id", "job_id", "attempt_id", "lease_id", "snapshot_id", "environment_hash", "os", "arch", "reserved_ms"] },
    TableSpec { since: 26, name: "test_job_event", columns: &["owner_id", "job_id", "seq", "state", "recorded_ms", "evidence_hash"] },
    TableSpec { since: 26, name: "test_job_result", columns: &["owner_id", "job_id", "project_id", "scope_kind", "namespace", "result_ref", "result_hash", "exit_code", "duration_ms", "recorded_ms"] },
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
    (15, "table", "model_revision"),
    (15, "table", "model_tag_revision"),
    (15, "table", "workspace_revision"),
    (15, "trigger", "model_revision_birth"),
    (15, "trigger", "model_revision_no_update"),
    (15, "trigger", "model_revision_no_delete"),
    (15, "trigger", "model_tag_birth"),
    (15, "trigger", "model_tag_no_update"),
    (15, "trigger", "model_tag_no_delete"),
    (15, "trigger", "workspace_revision_birth"),
    (15, "trigger", "workspace_revision_no_update"),
    (15, "trigger", "workspace_revision_no_delete"),
    (16, "table", "scheduled_job"),
    (16, "table", "scheduled_job_revision"),
    (16, "table", "scheduled_grant_ref"),
    (16, "table", "scheduled_occurrence"),
    (16, "index", "scheduled_due"),
    (16, "table", "scheduled_attempt"),
    (16, "index", "scheduled_active_job"),
    (16, "index", "scheduled_active_worker"),
    (16, "view", "scheduled_occurrence_status"),
    (16, "trigger", "scheduled_job_birth"),
    (16, "trigger", "scheduled_job_transition"),
    (16, "trigger", "scheduled_job_no_delete"),
    (16, "trigger", "scheduled_revision_birth"),
    (16, "trigger", "scheduled_revision_no_update"),
    (16, "trigger", "scheduled_revision_no_delete"),
    (16, "trigger", "scheduled_grant_birth"),
    (16, "trigger", "scheduled_grant_no_update"),
    (16, "trigger", "scheduled_grant_no_delete"),
    (16, "trigger", "scheduled_occurrence_birth"),
    (16, "trigger", "scheduled_occurrence_close"),
    (16, "trigger", "scheduled_occurrence_no_delete"),
    (16, "trigger", "scheduled_attempt_birth"),
    (16, "trigger", "scheduled_attempt_transition"),
    (16, "trigger", "scheduled_attempt_no_delete"),
    (17, "table", "question_request"),
    (17, "index", "question_pending_expiry"),
    (17, "table", "question_blocker"),
    (17, "table", "question_answer"),
    (17, "index", "question_one_complete"),
    (17, "trigger", "question_request_birth"),
    (17, "trigger", "question_request_transition"),
    (17, "trigger", "question_request_no_delete"),
    (17, "trigger", "question_blocker_birth"),
    (17, "trigger", "question_blocker_no_update"),
    (17, "trigger", "question_blocker_no_delete"),
    (17, "trigger", "question_answer_birth"),
    (17, "trigger", "question_complete"),
    (17, "trigger", "question_answer_no_update"),
    (17, "trigger", "question_answer_no_delete"),
    (18, "table", "tool_policy_revision"),
    (18, "table", "tool_policy_rule"),
    (18, "table", "tool_policy_seal"),
    (18, "table", "tool_call_intent"),
    (18, "table", "tool_approval"),
    (18, "table", "tool_call_event"),
    (18, "view", "tool_call_status"),
    (18, "trigger", "tool_policy_revision_birth"),
    (18, "trigger", "tool_policy_rule_birth"),
    (18, "trigger", "tool_policy_seal_birth"),
    (18, "trigger", "tool_call_intent_birth"),
    (18, "trigger", "tool_approval_birth"),
    (18, "trigger", "tool_call_event_birth"),
    (18, "trigger", "tool_policy_revision_duplicate"),
    (18, "trigger", "tool_policy_revision_no_update"),
    (18, "trigger", "tool_policy_revision_no_delete"),
    (18, "trigger", "tool_policy_rule_duplicate"),
    (18, "trigger", "tool_policy_rule_no_update"),
    (18, "trigger", "tool_policy_rule_no_delete"),
    (18, "trigger", "tool_policy_seal_duplicate"),
    (18, "trigger", "tool_policy_seal_no_update"),
    (18, "trigger", "tool_policy_seal_no_delete"),
    (18, "trigger", "tool_call_intent_duplicate"),
    (18, "trigger", "tool_call_intent_no_update"),
    (18, "trigger", "tool_call_intent_no_delete"),
    (18, "trigger", "tool_approval_duplicate"),
    (18, "trigger", "tool_approval_no_update"),
    (18, "trigger", "tool_approval_no_delete"),
    (18, "trigger", "tool_call_event_duplicate"),
    (18, "trigger", "tool_call_event_no_update"),
    (18, "trigger", "tool_call_event_no_delete"),
    (19, "table", "context_revision"),
    (19, "table", "context_item"),
    (19, "table", "context_summary_source"),
    (19, "table", "context_revision_item"),
    (19, "table", "context_receipt"),
    (19, "table", "context_compaction"),
    (19, "trigger", "context_revision_birth"),
    (19, "trigger", "context_item_birth"),
    (19, "trigger", "context_summary_source_birth"),
    (19, "trigger", "context_revision_item_birth"),
    (19, "trigger", "context_receipt_birth"),
    (19, "trigger", "context_compaction_birth"),
    (19, "trigger", "context_revision_duplicate"),
    (19, "trigger", "context_revision_no_update"),
    (19, "trigger", "context_revision_no_delete"),
    (19, "trigger", "context_item_duplicate"),
    (19, "trigger", "context_item_no_update"),
    (19, "trigger", "context_item_no_delete"),
    (19, "trigger", "context_summary_source_duplicate"),
    (19, "trigger", "context_summary_source_no_update"),
    (19, "trigger", "context_summary_source_no_delete"),
    (19, "trigger", "context_revision_item_duplicate"),
    (19, "trigger", "context_revision_item_no_update"),
    (19, "trigger", "context_revision_item_no_delete"),
    (19, "trigger", "context_receipt_duplicate"),
    (19, "trigger", "context_receipt_no_update"),
    (19, "trigger", "context_receipt_no_delete"),
    (19, "trigger", "context_compaction_duplicate"),
    (19, "trigger", "context_compaction_no_update"),
    (19, "trigger", "context_compaction_no_delete"),
    (20, "table", "attachment_record"),
    (20, "table", "attachment_derivative"),
    (20, "table", "retrieval_source_revision"),
    (20, "table", "retrieval_chunk"),
    (20, "table", "retrieval_source_seal"),
    (20, "view", "retrieval_current_source"),
    (20, "trigger", "attachment_birth"),
    (20, "trigger", "attachment_revoke_only"),
    (20, "trigger", "attachment_no_delete"),
    (20, "trigger", "attachment_derivative_birth"),
    (20, "trigger", "retrieval_source_birth"),
    (20, "trigger", "retrieval_chunk_birth"),
    (20, "trigger", "retrieval_seal_birth"),
    (20, "trigger", "attachment_derivative_duplicate"),
    (20, "trigger", "attachment_derivative_no_update"),
    (20, "trigger", "attachment_derivative_no_delete"),
    (20, "trigger", "retrieval_source_revision_duplicate"),
    (20, "trigger", "retrieval_source_revision_no_update"),
    (20, "trigger", "retrieval_source_revision_no_delete"),
    (20, "trigger", "retrieval_chunk_duplicate"),
    (20, "trigger", "retrieval_chunk_no_update"),
    (20, "trigger", "retrieval_chunk_no_delete"),
    (20, "trigger", "retrieval_source_seal_duplicate"),
    (20, "trigger", "retrieval_source_seal_no_update"),
    (20, "trigger", "retrieval_source_seal_no_delete"),
    (21, "table", "extension_installation"),
    (21, "table", "extension_revision"),
    (21, "table", "extension_activation"),
    (21, "table", "connector_account"),
    (21, "index", "connector_account_live"),
    (21, "table", "connector_catalog_revision"),
    (21, "table", "connector_tool"),
    (21, "table", "connector_catalog_seal"),
    (21, "table", "tool_exposure_revision"),
    (21, "table", "skill_selection_revision"),
    (21, "view", "extension_current_revision"),
    (21, "trigger", "extension_installation_birth"),
    (21, "trigger", "extension_installation_retire"),
    (21, "trigger", "extension_installation_no_delete"),
    (21, "trigger", "extension_revision_birth"),
    (21, "trigger", "extension_activation_birth"),
    (21, "trigger", "connector_account_birth"),
    (21, "trigger", "connector_account_revoke"),
    (21, "trigger", "connector_account_no_delete"),
    (21, "trigger", "connector_catalog_birth"),
    (21, "trigger", "connector_tool_birth"),
    (21, "trigger", "connector_catalog_seal_birth"),
    (21, "trigger", "tool_exposure_birth"),
    (21, "trigger", "skill_selection_birth"),
    (21, "trigger", "extension_revision_duplicate"),
    (21, "trigger", "extension_revision_no_update"),
    (21, "trigger", "extension_revision_no_delete"),
    (21, "trigger", "extension_activation_duplicate"),
    (21, "trigger", "extension_activation_no_update"),
    (21, "trigger", "extension_activation_no_delete"),
    (21, "trigger", "connector_catalog_revision_duplicate"),
    (21, "trigger", "connector_catalog_revision_no_update"),
    (21, "trigger", "connector_catalog_revision_no_delete"),
    (21, "trigger", "connector_tool_duplicate"),
    (21, "trigger", "connector_tool_no_update"),
    (21, "trigger", "connector_tool_no_delete"),
    (21, "trigger", "connector_catalog_seal_duplicate"),
    (21, "trigger", "connector_catalog_seal_no_update"),
    (21, "trigger", "connector_catalog_seal_no_delete"),
    (21, "trigger", "tool_exposure_revision_duplicate"),
    (21, "trigger", "tool_exposure_revision_no_update"),
    (21, "trigger", "tool_exposure_revision_no_delete"),
    (21, "trigger", "skill_selection_revision_duplicate"),
    (21, "trigger", "skill_selection_revision_no_update"),
    (21, "trigger", "skill_selection_revision_no_delete"),
    (22, "table", "provider_account_epoch"),
    (22, "index", "provider_account_live"),
    (22, "table", "provider_capability_revision"),
    (22, "table", "provider_session_binding"),
    (22, "table", "provider_turn_binding"),
    (22, "table", "provider_usage_receipt"),
    (22, "trigger", "provider_account_birth"),
    (22, "trigger", "provider_account_revoke"),
    (22, "trigger", "provider_account_no_delete"),
    (22, "trigger", "provider_capability_birth"),
    (22, "trigger", "provider_session_birth"),
    (22, "trigger", "provider_turn_birth"),
    (22, "trigger", "provider_usage_birth"),
    (22, "trigger", "provider_capability_revision_duplicate"),
    (22, "trigger", "provider_capability_revision_no_update"),
    (22, "trigger", "provider_capability_revision_no_delete"),
    (22, "trigger", "provider_session_binding_duplicate"),
    (22, "trigger", "provider_session_binding_no_update"),
    (22, "trigger", "provider_session_binding_no_delete"),
    (22, "trigger", "provider_turn_binding_duplicate"),
    (22, "trigger", "provider_turn_binding_no_update"),
    (22, "trigger", "provider_turn_binding_no_delete"),
    (22, "trigger", "provider_usage_receipt_duplicate"),
    (22, "trigger", "provider_usage_receipt_no_update"),
    (22, "trigger", "provider_usage_receipt_no_delete"),
    (23, "table", "node_identity_epoch"),
    (23, "index", "node_identity_live"),
    (23, "table", "node_inventory_revision"),
    (23, "table", "node_memory_domain"),
    (23, "table", "node_device"),
    (23, "table", "node_inventory_seal"),
    (23, "table", "resource_lease"),
    (23, "index", "resource_lease_held"),
    (23, "trigger", "node_identity_birth"),
    (23, "trigger", "node_identity_revoke"),
    (23, "trigger", "node_identity_no_delete"),
    (23, "trigger", "node_inventory_birth"),
    (23, "trigger", "node_memory_domain_birth"),
    (23, "trigger", "node_device_birth"),
    (23, "trigger", "node_inventory_seal_birth"),
    (23, "trigger", "resource_lease_birth"),
    (23, "trigger", "resource_lease_release"),
    (23, "trigger", "resource_lease_no_delete"),
    (23, "trigger", "node_inventory_revision_duplicate"),
    (23, "trigger", "node_inventory_revision_no_update"),
    (23, "trigger", "node_inventory_revision_no_delete"),
    (23, "trigger", "node_memory_domain_duplicate"),
    (23, "trigger", "node_memory_domain_no_update"),
    (23, "trigger", "node_memory_domain_no_delete"),
    (23, "trigger", "node_device_duplicate"),
    (23, "trigger", "node_device_no_update"),
    (23, "trigger", "node_device_no_delete"),
    (23, "trigger", "node_inventory_seal_duplicate"),
    (23, "trigger", "node_inventory_seal_no_update"),
    (23, "trigger", "node_inventory_seal_no_delete"),
    (24, "table", "delegation_budget"),
    (24, "table", "delegated_task"),
    (24, "table", "delegated_dependency"),
    (24, "table", "delegated_task_seal"),
    (24, "table", "delegated_attempt"),
    (24, "table", "delegated_event"),
    (24, "table", "delegated_result"),
    (24, "view", "delegated_task_status"),
    (24, "trigger", "delegation_budget_birth"),
    (24, "trigger", "delegated_task_birth"),
    (24, "trigger", "delegated_dependency_birth"),
    (24, "trigger", "delegated_task_seal_birth"),
    (24, "trigger", "delegated_attempt_birth"),
    (24, "trigger", "delegated_result_birth"),
    (24, "trigger", "delegated_event_birth"),
    (24, "trigger", "delegation_budget_duplicate"),
    (24, "trigger", "delegation_budget_no_update"),
    (24, "trigger", "delegation_budget_no_delete"),
    (24, "trigger", "delegated_task_duplicate"),
    (24, "trigger", "delegated_task_no_update"),
    (24, "trigger", "delegated_task_no_delete"),
    (24, "trigger", "delegated_dependency_duplicate"),
    (24, "trigger", "delegated_dependency_no_update"),
    (24, "trigger", "delegated_dependency_no_delete"),
    (24, "trigger", "delegated_task_seal_duplicate"),
    (24, "trigger", "delegated_task_seal_no_update"),
    (24, "trigger", "delegated_task_seal_no_delete"),
    (24, "trigger", "delegated_attempt_duplicate"),
    (24, "trigger", "delegated_attempt_no_update"),
    (24, "trigger", "delegated_attempt_no_delete"),
    (24, "trigger", "delegated_event_duplicate"),
    (24, "trigger", "delegated_event_no_update"),
    (24, "trigger", "delegated_event_no_delete"),
    (24, "trigger", "delegated_result_duplicate"),
    (24, "trigger", "delegated_result_no_update"),
    (24, "trigger", "delegated_result_no_delete"),
    (24, "table", "memory_consent_revision"),
    (24, "table", "project_memory_revision"),
    (24, "view", "project_memory_consent_current"),
    (24, "trigger", "memory_consent_birth"),
    (24, "trigger", "project_memory_birth"),
    (24, "trigger", "memory_consent_revision_duplicate"),
    (24, "trigger", "memory_consent_revision_no_update"),
    (24, "trigger", "memory_consent_revision_no_delete"),
    (24, "trigger", "project_memory_revision_duplicate"),
    (24, "trigger", "project_memory_revision_no_update"),
    (24, "trigger", "project_memory_revision_no_delete"),
    (25, "table", "project_root_revision"),
    (25, "table", "workspace_delta"),
    (25, "table", "workspace_snapshot_lease"),
    (25, "index", "workspace_snapshot_held"),
    (25, "table", "workspace_transfer_receipt"),
    (25, "table", "patch_bundle"),
    (25, "table", "patch_review"),
    (25, "table", "patch_apply_intent"),
    (25, "table", "patch_apply_receipt"),
    (25, "trigger", "project_root_birth"),
    (25, "trigger", "workspace_delta_birth"),
    (25, "trigger", "workspace_snapshot_birth"),
    (25, "trigger", "workspace_snapshot_release"),
    (25, "trigger", "workspace_snapshot_no_delete"),
    (25, "trigger", "workspace_transfer_birth"),
    (25, "trigger", "patch_bundle_birth"),
    (25, "trigger", "patch_review_birth"),
    (25, "trigger", "patch_apply_birth"),
    (25, "trigger", "patch_apply_receipt_birth"),
    (25, "trigger", "project_root_revision_duplicate"),
    (25, "trigger", "project_root_revision_no_update"),
    (25, "trigger", "project_root_revision_no_delete"),
    (25, "trigger", "workspace_delta_duplicate"),
    (25, "trigger", "workspace_delta_no_update"),
    (25, "trigger", "workspace_delta_no_delete"),
    (25, "trigger", "workspace_transfer_receipt_duplicate"),
    (25, "trigger", "workspace_transfer_receipt_no_update"),
    (25, "trigger", "workspace_transfer_receipt_no_delete"),
    (25, "trigger", "patch_bundle_duplicate"),
    (25, "trigger", "patch_bundle_no_update"),
    (25, "trigger", "patch_bundle_no_delete"),
    (25, "trigger", "patch_review_duplicate"),
    (25, "trigger", "patch_review_no_update"),
    (25, "trigger", "patch_review_no_delete"),
    (25, "trigger", "patch_apply_intent_duplicate"),
    (25, "trigger", "patch_apply_intent_no_update"),
    (25, "trigger", "patch_apply_intent_no_delete"),
    (25, "trigger", "patch_apply_receipt_duplicate"),
    (25, "trigger", "patch_apply_receipt_no_update"),
    (25, "trigger", "patch_apply_receipt_no_delete"),
    (25, "trigger", "node_snapshot_revoke_time"),
    (26, "table", "test_profile_revision"),
    (26, "table", "test_job"),
    (26, "table", "test_job_attempt"),
    (26, "table", "test_job_event"),
    (26, "table", "test_job_result"),
    (26, "view", "test_job_status"),
    (26, "trigger", "test_profile_birth"),
    (26, "trigger", "test_job_birth"),
    (26, "trigger", "test_attempt_birth"),
    (26, "trigger", "test_result_birth"),
    (26, "trigger", "test_event_birth"),
    (26, "trigger", "test_profile_revision_duplicate"),
    (26, "trigger", "test_profile_revision_no_update"),
    (26, "trigger", "test_profile_revision_no_delete"),
    (26, "trigger", "test_job_duplicate"),
    (26, "trigger", "test_job_no_update"),
    (26, "trigger", "test_job_no_delete"),
    (26, "trigger", "test_job_attempt_duplicate"),
    (26, "trigger", "test_job_attempt_no_update"),
    (26, "trigger", "test_job_attempt_no_delete"),
    (26, "trigger", "test_job_event_duplicate"),
    (26, "trigger", "test_job_event_no_update"),
    (26, "trigger", "test_job_event_no_delete"),
    (26, "trigger", "test_job_result_duplicate"),
    (26, "trigger", "test_job_result_no_update"),
    (26, "trigger", "test_job_result_no_delete"),
    (26, "trigger", "resource_lease_release_event_time"),
    (26, "trigger", "snapshot_lease_release_event_time"),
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

// Verify new canonical objects on ordinary open without treating unrelated
// extensions as trusted backup data.
pub(crate) async fn verify_canonical_metadata(conn: &mut SqliteConnection, version: i64) -> Result<()> {
    for &(since, kind, name) in OBJECTS {
        if since < 15 || since > version { continue; }
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM sqlite_schema WHERE type=? AND name=? AND sql IS NOT NULL")
            .bind(kind).bind(name).fetch_one(&mut *conn).await?;
        if count != 1 { return Err(StoreError::Integrity); }
    }
    for table in TABLES.iter().filter(|t| t.since >= 15 && t.since <= version) {
        let cols: Vec<String> = sqlx::query_scalar("SELECT name FROM pragma_table_xinfo(?) ORDER BY cid LIMIT ?")
            .bind(table.name).bind((table.columns.len()+1) as i64).fetch_all(&mut *conn).await?;
        if !cols.iter().map(String::as_str).eq(table.columns.iter().copied()) {
            return Err(StoreError::Integrity);
        }
    }
    Ok(())
}

// All retained canonical metadata is excluded from unencrypted fixtures and
// from incomplete restore reconciliation, even when only a tombstone remains.
pub(crate) async fn canonical_metadata_present(conn: &mut SqliteConnection, version: i64) -> Result<bool> {
    for table in TABLES.iter().filter(|t| t.since >= 14 && t.since <= version) {
        let query = format!("SELECT EXISTS(SELECT 1 FROM {})", table.name);
        let present: i64 = sqlx::query_scalar(&query).fetch_one(&mut *conn).await?;
        if present != 0 { return Ok(true); }
    }
    Ok(false)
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
    let fixture_blocked = canonical_metadata_present(conn, version).await? || tables.iter().any(|t| {
        t.rows != 0
            && matches!(
                t.table,
                "conversation" | "owner_workspace" | "owner_preference" | "maintenance_window"
                    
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
