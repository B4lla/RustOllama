//! F01 storage foundation. Authentication belongs to the caller, not this crate.
//! All calls are trusted in-process calls. The instance owns the database lease.
mod attachment_content;
mod backup_content;
mod backup_envelope;
mod backup_inventory;
mod backup_manifest;
mod backup_rotation;
mod backup_vault;
#[cfg(any(windows, test))]
mod backup_vault_disk;
#[cfg(windows)]
mod backup_vault_windows;
mod cas_metadata;
mod cas_retention;
mod catalog;
mod compaction_policy;
#[cfg(feature = "tool-scope")]
mod connector_call;
#[cfg(feature = "tool-scope")]
pub mod connector_dispatch;
mod connector_metadata;
mod context_attachment;
mod context_compaction;
mod context_metadata;
mod context_payload;
mod context_toolset;
#[cfg(feature = "tool-scope")]
mod credential_broker;
#[cfg(all(target_os = "linux", feature = "credential-host"))]
mod credential_host;
#[cfg(all(windows, feature = "credential-windows"))]
mod credential_host_windows;
#[cfg(all(windows, feature = "credential-windows"))]
mod windows_catalog;
#[cfg(all(windows, feature = "credential-windows"))]
mod windows_provider_selection;
#[cfg(all(windows, feature = "credential-windows"))]
pub use windows_provider_selection::{ProviderSelection,ProviderSelectionPage,SelectionState};
mod cursors;
mod delegation_admission;
mod delegation_context;
mod delegation_fan_in;
mod delegation_lifecycle;
mod delegation_metadata;
mod delegation_workflow;
#[cfg(feature = "tool-scope")]
mod effective_tool_policy;
mod events;
mod extension_metadata;
mod harness_history;
mod history;
mod local_owner;
mod maintenance;
mod model_import;
mod node_authority;
mod node_metadata;
mod owner_preferences;
mod persisted_inventory;
mod physical_cas;
mod product;
mod project_memory_metadata;
mod provider_metadata;
mod provider_sessions;
mod question_broker;
mod ranked_retrieval;
mod replay_grants;
mod restore_audit;
mod restore_content;
mod retrieval_metadata;
mod revision_metadata;
mod run_sessions;
mod scheduled_jobs;
mod scheduled_recovery;
mod scheduled_review;
mod schema_document;
mod sessions;
mod settings;
mod skill_content;
mod storage;
mod structured_history;
mod sync_metadata;
mod test_input_review;
mod test_lifecycle;
mod test_metadata;
mod tool_arguments;
mod tool_intent_metadata;
mod tool_policy_metadata;
mod workspace_manifest;
mod workspace_receive;

pub use backup_content::BackupContentPreflight;
pub use backup_envelope::{
    BackupEnvelopeError, BackupLabKey, MAX_LAB_BACKUP_BLOBS, MAX_LAB_BACKUP_BYTES, OpenedLabBackup,
    open_lab_backup, seal_lab_backup,
};
pub use backup_inventory::{BackupPreflight, BackupTableCount};
pub use backup_manifest::{
    BACKUP_MANIFEST_VERSION, BackupManifest, CasInventory, CiphertextReceipt,
    MAX_BACKUP_MANIFEST_BYTES, ManifestError,
};
pub use backup_rotation::{
    MAX_ROTATION_BYTES, MAX_ROTATION_ENTRIES, ROTATION_DAILY, ROTATION_WEEKLY, RotationEntry,
    RotationError, RotationPreview, preview_lab_rotation,
};
pub use backup_vault::{
    BackupKeyVersion, BackupVaultError, LabBackupVault, open_versioned_lab_backup,
    rotate_lab_backup_key, seal_versioned_lab_backup,
};
#[cfg(windows)]
pub use backup_vault_windows::WindowsDpapiBackupVault;
pub use cas_metadata::{
    BlobMetadata, CasLeasePage, CasLeaseRecord, CasNamespace, CasObject, CasReference,
    CasReferencePage,
};
pub use cas_retention::{
    CAS_ORPHAN_GRACE_MS, CasCleanupPreview, CasOrphanCandidate, CasOrphanMark, CasOrphanState,
    CasOrphanStatus, CasQuotaDraft, CasQuotaStatus, CasRetirementCandidate, CasRetirementReceipt,
    CasVolumeQuota,
};
pub use catalog::{MAX_PROJECT_NAME_BYTES, ProjectRecord, ProjectRef, WorkspaceRecord};
pub use compaction_policy::{
    CompactionAssessment, CompactionAttemptRecord, CompactionAttemptState, CompactionMode,
    CompactionPolicyDraft, CompactionPolicyRecord, CompactionReadiness,
};
#[cfg(feature = "tool-scope")]
pub use connector_call::{ConnectorCallSpec, DispatchIdentity};
pub use connector_metadata::{
    CatalogDraft, CatalogKey, CatalogSnapshot, CatalogTool, ConnectorAccountKey,
    ConnectorAccountPage, ConnectorAccountSummary, ConnectorCatalogState, ConnectorEnvironment, ExposureMode, ExposureSelection,
};
pub use context_attachment::{ContextAttachmentDraft, ContextAttachmentStatus};
pub use context_metadata::{
    ContextCategory, ContextChange, ContextChangeKind, ContextConfidentiality, ContextItemDraft,
    ContextMember, ContextRevisionDraft, ContextRevisionRecord, TokenObservation,
};
pub use context_payload::{
    ContextPayload, ContextPayloadItem, ContextPayloadLimits, ContextRenderBinding,
};
pub use context_toolset::{
    ConnectorSchemaDraft, ContextTool, ContextToolSchema, ContextToolset, StoredContextToolSchema,
};
#[cfg(feature = "tool-scope")]
pub use credential_broker::{
    BrokerGrantDraft, BrokerGrantKey, BrokerGrantState, BrokerGrantStatus, BrokerJob, BrokerPeer,
    BrokerRequest, BrokerResolution, BrokerReview, GitBrokerAccount, GitBrokerHost,
};
pub use delegation_admission::{
    AgentPlacement, DelegationAttemptKey, DelegationFence, DelegationReadiness, PlacementChoice,
    PlacementMode,
};
pub use delegation_fan_in::{DependencyBundle, FanInLimits};
pub use delegation_lifecycle::{AgentStop, DelegatedResultContent, DelegatedResultDraft, RemoteAgentBinding, RemoteAgentRecoveryRef, RemoteAgentRecoveryStatus};
pub use delegation_metadata::{
    DelegatedAccess, DelegatedState, DelegatedTaskDraft, DelegatedTaskRecord,
    DelegationBudgetDraft, DelegationPage, DelegationRecovery,
};
pub use delegation_workflow::{
    DelegatedQuestionInput, DelegationCancellation, DelegationPlanEntry,
};
#[cfg(feature = "tool-scope")]
pub use effective_tool_policy::{EffectivePolicy, PolicyLayer, ReviewReadiness};
pub use events::{EventRecord, GuardedRecovery, RecoveryReport, RunWriter};
pub use extension_metadata::{
    ActiveConnectorManifest, ExtensionDraft, ExtensionKind, ExtensionPage, ExtensionRevisionDraft, ExtensionSummary,
    SkillMode, SkillSelection,
};
pub use harness_history::{HarnessHistoryScope, MAX_HARNESS_EVENTS};
pub use history::{
    ChatDescription, ConversationSummary, HistoryDraft, HistoryMessage,
    MAX_CONVERSATION_TITLE_BYTES, MAX_MESSAGE_BYTES, MessageRole, ProviderCompactionOutcome,
    ProviderCompactionReceipt, ProviderMaintenance, ProviderTerminalDraft,
};
pub use local_owner::OwnerSummary;
pub use maintenance::{
    CHECK_BATCH_LIMIT, CheckAdmission, CheckCancelReason, CheckDetailPage, CheckDispatchOutcome,
    CheckHistoryEvent, CheckHistorySource, CheckInventory, CheckJob, CheckJobDetail, CheckJobPage,
    CheckJobRecord, CheckJobState, CheckJobSummary, CheckQueueMutation, CheckQueueSnapshot,
    CheckWindow, ScheduledCheckPage, ScheduledCheckRecord,
};
pub use model_import::{GgufImportDraft, GgufManifest, ImportedGguf};
pub use node_authority::{
    PairingChallenge, PairingOutcome, PairingRecord, PairingReview, RemoteWorkspaceClaim,
    RemoteWorkspaceClaimOutcome, RemoteWorkspaceDirection, RemoteWorkspaceGrant,
    RemoteWorkspaceGrantDraft, RemoteWorkspaceGrantStatus, RemoteWorkspacePeer,
};
pub use node_metadata::{
    CapacityObservation, InventoryDraft, InventoryRecord, MemoryDomain, MemoryDomainKind,
    NodeDevice, NodeDeviceKind, NodeKey, ResourceKind, ResourcePage, ResourceRecord,
    ResourceReservation,
};
pub use owner_preferences::{PreferenceScope, ResolvedPreference};
pub use persisted_inventory::{
    InstalledModelCursor, InstalledModelPage, InstalledModelReference, SavedAttachmentPage,
    SavedAttachmentReference,
};
pub use physical_cas::{
    CasAudit, CasAuditLimits, CasPhysicalLimits, MAX_CAS_INLINE_BYTES, VerifiedBlob,
};
pub use product::ProductPreferences;
pub use project_memory_metadata::{
    MemoryConsent, MemoryKind, ProjectMemoryDraft, ProjectMemoryPage, ProjectMemoryRecord,
};
pub use provider_metadata::{
    BillingKind, CapabilityDraft, CapabilityRecord, ProviderAccountDraft, ProviderAccountKey,
    ProviderAccountPage, ProviderAccountSummary, ProviderBinding, ProviderKind, UsageDraft,
    UsageMetric, UsagePage, UsageRecord,
};
pub use provider_sessions::{ProviderSessionState, SavedProviderSession, SavedProviderSessionPage};
pub use question_broker::{
    AnswerDraft, AnswerPage, AnswerReceipt, QuestionDraft, QuestionPage, QuestionState,
    QuestionSummary,
};
pub use ranked_retrieval::{RankedFragment, RankedHit, RankedSelection, RetrievalSearchLimits};
pub use replay_grants::{ReplayEvent, ReplayMetadata};
pub use restore_audit::{MAX_RESTORE_AUDIT_ROWS, RestoreAudit};
pub use restore_content::RestoreContentAudit;
pub use retrieval_metadata::{
    AttachmentDerivative, AttachmentDraft, AttachmentMedia, AttachmentPage, AttachmentSummary,
    DerivativeKind, RetrievalChunk, RetrievalChunkPage, RetrievalDraft, RetrievalHead,
    RetrievalPage,
};
pub use revision_metadata::{
    ModelRevisionPage, ModelRevisionRecord, ModelTagPage, ModelTagRecord, ModelTagTarget,
    WorkspaceHead, WorkspaceRevisionPage, WorkspaceRevisionRecord, WorkspaceSnapshot,
};
pub use run_sessions::RunSessionRef;
pub use scheduled_jobs::{
    MissedPolicy, PlannedOccurrence, ScheduleArtifact, ScheduleDraft, ScheduleRule, ScheduleTarget,
    ScheduledJobPage, ScheduledJobSummary, ScheduledOccurrencePage, ScheduledOccurrenceSummary,
    ScheduledState,
};
pub use scheduled_recovery::{AttemptRecord, AttemptState, ScheduleRecoveryReport};
pub use scheduled_review::{
    ScheduleMissedClosure, SchedulePayloadProof, ScheduleTimingReview, ScheduleWindow,
    ScheduleWindowEntry,
};
pub use schema_document::validate_schema_document;
pub use sessions::{BrowserSessionScope, SessionSummary};
pub use settings::{Language, PortablePreferences, Scope, Setting, SettingKey, Theme};
pub use skill_content::{
    SkillContent, SkillContentKey, SkillDocumentMetadata, SkillLoadMode, parse_flat_skill_document,
};
pub use storage::{
    CURRENT_SCHEMA_VERSION, FixtureSnapshotReceipt, Instance, LabBundleReceipt,
    NATIVE_REGISTRY_DIR, Status, export_versioned_fixture_bundle, restore_new,
    restore_reviewed_fixture, restore_sealed_fixture_file, restore_versioned_fixture_bundle,
    restore_versioned_fixture_file, review_fixture_snapshot, review_sealed_fixture_file,
    review_versioned_fixture_bundle, review_versioned_fixture_file, seal_reviewed_fixture_file,
    seal_versioned_fixture_file,
};
#[cfg(any(target_os = "linux", all(windows,feature="credential-windows")))]
pub use storage::{OfflineProviderSession, OfflineRequest, OfflineSnapshot, review_existing};
pub use structured_history::{
    MAX_STRUCTURED_ARCHIVE_BYTES, StructuredArchive, StructuredArchiveKey,
};
pub use sync_metadata::{
    DeltaDraft, PatchDecision, PatchDraft, PatchPage, PatchRecord, PatchReviewDraft, PatchState,
    RootDraft, RootPage, RootRecord, SnapshotDraft, SnapshotPage, SnapshotRecord, TransferDraft,
    TransferStatus,
};
pub use test_input_review::TestInputReview;
pub use test_lifecycle::{
    TestAttemptDraft, TestAttemptKey, TestOutputDraft, TestStop, TestStopEvidence,
    VerifiedTestOutput,
};
pub use test_metadata::{
    TestArch, TestJobDraft, TestJobPage, TestJobRecord, TestJobState, TestOs, TestProfileDraft,
    TestProfileRecord, TestRecovery, TestResultRecord,
};
pub use tool_arguments::validate_tool_arguments;
pub use tool_intent_metadata::{
    DeclaredDecision, ToolAuditEvent, ToolDecision, ToolIntent, ToolIntentPage, ToolIntentSummary,
    ToolJournalState, ToolRecoveryReport,
};
pub use tool_policy_metadata::{
    PolicyDecision, ToolAction, ToolPolicyPage, ToolPolicyRevisionSummary, ToolPolicyRule,
    ToolPolicySnapshot,
};
pub use workspace_manifest::{
    OverlayDisposition, OverlayFileReview, VerifiedWorkspaceManifest, WorkspaceChange,
    WorkspaceChangeKind, WorkspaceDeltaPlan, WorkspaceFile, WorkspaceFileReferencePage,
    WorkspaceFileReferenceQuery, WorkspaceManifestLimits, WorkspaceOverlayReview,
    WorkspaceRootFence,
};
pub use workspace_receive::{
    MaterializedWorkspace, ReceiveBlob, ReceiveChunk, ReceiveOutcome, ReceiveProgress,
    WorkspaceReceiveLimits, WorkspaceReceiveOffer, WorkspaceReceivePlan,
};

use std::{error::Error, fmt, io};

#[derive(Debug)]
pub enum StoreError {
    Io(io::Error),
    Sql(sqlx::Error),
    Busy,
    UnsafePath,
    MissingDatabase,
    UnsupportedSchema(i64),
    InvalidScope,
    CasTransition,
    CasLimit,
    BackupEnvelope(BackupEnvelopeError),
    BackupVault(BackupVaultError),
    SnapshotReceiptMismatch,
    ModelImport,
    AttachmentContent,
    CasCancelled,
    CasContentMismatch,
    CasBlobMissing,
    CasMetadataCommitUnknown,
    ContextTransition,
    NodeTransition,
    DelegationTransition,
    MemoryTransition,
    SyncTransition,
    TestTransition,
    ExtensionTransition,
    QuestionTransition,
    AuthorityTransition,
    RetrievalTransition,
    ProviderTransition,
    RevisionTransition,
    ScheduleTransition,
    CatalogUnavailable,
    InvalidCatalogPage,
    InvalidProjectName,
    OwnerBinding,
    ReplayGrant,
    RunBinding,
    JobTransition,
    InvalidJobPage,
    InvalidJobBatch,
    MaintenanceClock,
    HistoryUnavailable,
    InvalidHistory,
    InvalidConversationTitle,
    SessionUnavailable,
    InvalidSessionPage,
    HistorySnapshotBlocked,
    BackupInventoryUnavailable,
    SourceChanged,
    PublicationDurabilityUnknown(io::Error),
    RestoreAuditUnavailable,
    JobCheckFailed,
    InvalidEvent,
    IntegerRange,
    Integrity,
}

// Deliberately do not render DB statements, values, or filesystem paths.
impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(_) => f.write_str("storage I/O failed"),
            Self::Sql(_) => f.write_str("SQLite operation failed"),
            Self::Busy => f.write_str("data directory already leased"),
            Self::UnsafePath => f.write_str("unsafe or unsupported storage path"),
            Self::MissingDatabase => f.write_str("database does not exist; initialize explicitly"),
            Self::UnsupportedSchema(v) => write!(f, "unsupported schema version: {v}"),
            Self::OwnerBinding => f.write_str("local owner already bound to another principal or owner"),
            Self::JobCheckFailed => f.write_str("maintenance integrity check did not succeed"),
            Self::HistoryUnavailable => f.write_str("conversation unavailable or duplicate identity"),
            Self::SessionUnavailable => f.write_str("session transition unavailable"),
            Self::InvalidSessionPage => f.write_str("invalid session page limit"),
            Self::InvalidHistory => f.write_str("invalid history input or page limit"),
            Self::InvalidConversationTitle => f.write_str("invalid conversation title"),
            Self::InvalidProjectName => f.write_str("invalid project display name"),
            Self::RestoreAuditUnavailable => f.write_str("restore metadata audit unavailable or incomplete"),
            Self::SourceChanged => f.write_str("restore source changed; candidate not published"),
            Self::PublicationDurabilityUnknown(_) => f.write_str("file published; directory sync failed, durability unknown; inspect before retry"),
            Self::BackupInventoryUnavailable => f.write_str("backup schema inventory unavailable or unrecognized"),
            Self::HistorySnapshotBlocked => f.write_str("laboratory snapshot blocked: history, catalog, preferences, schedules or tombstones present"),
            Self::InvalidJobPage => f.write_str("invalid maintenance job page limit"),
            Self::InvalidJobBatch => f.write_str("invalid maintenance job batch: expected 1–16 distinct IDs"),
            Self::MaintenanceClock => f.write_str("maintenance clock discontinuity; stop and inspect durable job status"),
            Self::JobTransition => f.write_str("maintenance job transition unavailable"),
            Self::RunBinding => f.write_str("run session binding unavailable"),
            Self::ReplayGrant => f.write_str("replay grant unavailable"),
            Self::CatalogUnavailable => f.write_str("catalog transition unavailable"),
            Self::InvalidCatalogPage => f.write_str("invalid catalog page limit"),
            Self::InvalidScope => f.write_str("invalid or missing configuration scope"),
            Self::CasTransition => f.write_str("CAS metadata transition unavailable"),
            Self::CasLimit => f.write_str("CAS byte or entry limit exceeded"),
            Self::BackupEnvelope(error) => fmt::Display::fmt(error, f),
            Self::BackupVault(error) => fmt::Display::fmt(error, f),
            Self::SnapshotReceiptMismatch => f.write_str("fixture snapshot receipt mismatch"),
            Self::ModelImport => f.write_str("GGUF import or verification failed"),
            Self::AttachmentContent => f.write_str("attachment content or range validation failed"),
            Self::CasCancelled => f.write_str("CAS import cancelled"),
            Self::CasContentMismatch => f.write_str("CAS content length or digest mismatch"),
            Self::CasBlobMissing => f.write_str("CAS physical blob missing"),
            Self::CasMetadataCommitUnknown => f.write_str("CAS bytes published; metadata commit not confirmed; inspect before retry"),
            Self::ContextTransition => f.write_str("context metadata transition unavailable"),
            Self::NodeTransition => f.write_str("node resource metadata transition unavailable"),
            Self::DelegationTransition => f.write_str("delegation metadata transition unavailable"),
            Self::MemoryTransition => f.write_str("project memory metadata transition unavailable"),
            Self::SyncTransition => f.write_str("workspace sync metadata transition unavailable"),
            Self::TestTransition => f.write_str("test job metadata transition unavailable"),
            Self::ExtensionTransition => f.write_str("extension metadata transition unavailable"),
            Self::QuestionTransition => f.write_str("question transition unavailable"),
            Self::AuthorityTransition => f.write_str("tool authority transition unavailable"),
            Self::RetrievalTransition => f.write_str("retrieval metadata transition unavailable"),
            Self::ProviderTransition => f.write_str("provider metadata transition unavailable"),
            Self::RevisionTransition => f.write_str("revision metadata transition unavailable"),
            Self::ScheduleTransition => f.write_str("scheduled draft transition unavailable"),
            Self::InvalidEvent => f.write_str("invalid event identity, sequence, version or state"),
            Self::IntegerRange => f.write_str("integer outside SQLite range"),
            Self::Integrity => f.write_str("database integrity or schema check failed"),
        }
    }
}
impl Error for StoreError {}
impl From<io::Error> for StoreError {
    fn from(value: io::Error) -> Self {
        Self::Io(value)
    }
}
impl From<sqlx::Error> for StoreError {
    fn from(value: sqlx::Error) -> Self {
        Self::Sql(value)
    }
}

pub type Result<T> = std::result::Result<T, StoreError>;

#[cfg(feature = "f24-experiments")]
pub mod f24;

#[cfg(feature = "tool-scope")]
mod tool_scope;

// Rebuildable metadata cache, separate from the product state DB.
pub mod marketplace_cache;
pub mod remote_installation;
