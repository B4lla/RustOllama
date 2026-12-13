//! F01 storage foundation. Authentication belongs to the caller, not this crate.
//! All calls are trusted in-process calls. The instance owns the database lease.
mod backup_inventory;
mod backup_content;
mod backup_envelope;
mod backup_vault;
#[cfg(any(windows, test))]
mod backup_vault_disk;
#[cfg(windows)]
mod backup_vault_windows;
mod restore_content;
mod backup_manifest;
mod backup_rotation;
mod catalog;
mod cas_metadata;
mod physical_cas;
mod model_import;
mod ranked_retrieval;
mod persisted_inventory;
mod cas_retention;
mod context_metadata;
mod attachment_content;
mod context_attachment;
mod node_metadata;
mod node_authority;
mod delegation_metadata;
mod delegation_admission;
mod delegation_lifecycle;
mod delegation_fan_in;
mod delegation_workflow;
mod delegation_context;
mod context_payload;
mod compaction_policy;
mod project_memory_metadata;
mod sync_metadata;
mod workspace_manifest;
mod workspace_receive;
mod test_input_review;
mod test_lifecycle;
mod test_metadata;
mod extension_metadata;
mod skill_content;
mod schema_document;
mod context_toolset;
mod tool_arguments;
#[cfg(feature = "tool-scope")]
mod connector_call;
#[cfg(feature = "tool-scope")]
mod credential_broker;
#[cfg(all(target_os = "linux", feature = "credential-host"))]
mod credential_host;
mod connector_metadata;
mod question_broker;
mod tool_policy_metadata;
mod tool_intent_metadata;
#[cfg(feature = "tool-scope")]
mod effective_tool_policy;
mod context_compaction;
mod retrieval_metadata;
mod provider_metadata;
mod provider_sessions;
mod revision_metadata;
mod scheduled_jobs;
mod scheduled_recovery;
mod scheduled_review;
mod cursors;
mod events;
mod harness_history;
mod history;
mod local_owner;
mod maintenance;
mod owner_preferences;
mod product;
mod replay_grants;
mod restore_audit;
mod run_sessions;
mod sessions;
mod settings;
mod storage;
mod structured_history;

pub use backup_content::BackupContentPreflight;
pub use backup_envelope::{BackupEnvelopeError,BackupLabKey,OpenedLabBackup,MAX_LAB_BACKUP_BLOBS,MAX_LAB_BACKUP_BYTES,open_lab_backup,seal_lab_backup};
pub use backup_vault::{BackupKeyVersion,BackupVaultError,LabBackupVault,open_versioned_lab_backup,rotate_lab_backup_key,seal_versioned_lab_backup};
#[cfg(windows)]
pub use backup_vault_windows::WindowsDpapiBackupVault;
pub use restore_content::RestoreContentAudit;
pub use backup_inventory::{BackupPreflight, BackupTableCount};
pub use backup_manifest::{
    BACKUP_MANIFEST_VERSION, BackupManifest, CasInventory, CiphertextReceipt,
    MAX_BACKUP_MANIFEST_BYTES, ManifestError,
};
pub use backup_rotation::{
    MAX_ROTATION_BYTES, MAX_ROTATION_ENTRIES, ROTATION_DAILY, ROTATION_WEEKLY, RotationEntry,
    RotationError, RotationPreview, preview_lab_rotation,
};
pub use skill_content::{SkillDocumentMetadata,SkillContentKey,SkillContent,SkillLoadMode,parse_flat_skill_document};
pub use schema_document::validate_schema_document;
pub use context_toolset::{ContextTool,ContextToolset,ContextToolSchema,ConnectorSchemaDraft,StoredContextToolSchema};
pub use tool_arguments::validate_tool_arguments;
#[cfg(feature = "tool-scope")]
pub use connector_call::ConnectorCallSpec;
#[cfg(feature = "tool-scope")]
pub use credential_broker::{GitBrokerHost,GitBrokerAccount,BrokerJob,BrokerPeer,BrokerRequest,BrokerReview,BrokerGrantDraft,BrokerGrantKey,BrokerGrantState,BrokerGrantStatus,BrokerResolution};
pub use extension_metadata::{ExtensionKind,ExtensionDraft,ExtensionRevisionDraft,ExtensionSummary,ExtensionPage,SkillMode,SkillSelection};
pub use connector_metadata::{ConnectorEnvironment,ConnectorAccountKey,CatalogKey,CatalogTool,CatalogDraft,CatalogSnapshot,ExposureMode,ExposureSelection};
pub use question_broker::{QuestionDraft,QuestionState,QuestionSummary,QuestionPage,AnswerDraft,AnswerReceipt,AnswerPage};
pub use tool_policy_metadata::{ToolAction,PolicyDecision,ToolPolicyRule,ToolPolicySnapshot,ToolPolicyRevisionSummary,ToolPolicyPage};
pub use tool_intent_metadata::{ToolIntent,DeclaredDecision,ToolDecision,ToolJournalState,ToolIntentSummary,ToolIntentPage,ToolAuditEvent,ToolRecoveryReport};
#[cfg(feature = "tool-scope")]
pub use effective_tool_policy::{EffectivePolicy,PolicyLayer,ReviewReadiness};
pub use node_authority::{PairingChallenge,PairingReview,PairingOutcome,PairingRecord,RemoteWorkspaceDirection,RemoteWorkspaceGrantDraft,RemoteWorkspaceGrant,RemoteWorkspacePeer,RemoteWorkspaceClaim,RemoteWorkspaceClaimOutcome,RemoteWorkspaceGrantStatus};
pub use node_metadata::{NodeKey,MemoryDomainKind,CapacityObservation,MemoryDomain,NodeDeviceKind,NodeDevice,InventoryDraft,InventoryRecord,ResourceKind,ResourceReservation,ResourceRecord,ResourcePage};
pub use delegation_admission::{DelegationFence,AgentPlacement,PlacementMode,PlacementChoice,DelegationAttemptKey,DelegationReadiness};
pub use delegation_lifecycle::{AgentStop,DelegatedResultDraft,DelegatedResultContent};
pub use delegation_fan_in::{FanInLimits,DependencyBundle};
pub use delegation_workflow::{DelegatedQuestionInput,DelegationCancellation,DelegationPlanEntry};
pub use compaction_policy::{CompactionMode,CompactionPolicyDraft,CompactionPolicyRecord,CompactionAttemptState,CompactionAttemptRecord,CompactionReadiness,CompactionAssessment};
pub use context_payload::{ContextPayload,ContextPayloadItem,ContextPayloadLimits,ContextRenderBinding};
pub use delegation_metadata::{DelegationBudgetDraft,DelegatedAccess,DelegatedTaskDraft,DelegatedState,DelegatedTaskRecord,DelegationPage,DelegationRecovery};
pub use project_memory_metadata::{MemoryKind,MemoryConsent,ProjectMemoryDraft,ProjectMemoryRecord,ProjectMemoryPage};
pub use workspace_receive::{WorkspaceReceiveLimits,WorkspaceReceivePlan,WorkspaceReceiveOffer,ReceiveBlob,ReceiveChunk,ReceiveProgress,ReceiveOutcome,MaterializedWorkspace};
pub use workspace_manifest::{WorkspaceFileReferencePage,WorkspaceFileReferenceQuery,WorkspaceManifestLimits,WorkspaceFile,WorkspaceRootFence,VerifiedWorkspaceManifest,WorkspaceChangeKind,WorkspaceChange,WorkspaceDeltaPlan,OverlayDisposition,OverlayFileReview,WorkspaceOverlayReview};
pub use test_input_review::TestInputReview;
pub use test_lifecycle::{TestAttemptDraft,TestAttemptKey,TestStop,TestStopEvidence,TestOutputDraft,VerifiedTestOutput};
pub use sync_metadata::{RootDraft,RootRecord,RootPage,DeltaDraft,SnapshotDraft,TransferStatus,TransferDraft,SnapshotRecord,SnapshotPage,PatchDraft,PatchDecision,PatchReviewDraft,PatchState,PatchRecord,PatchPage};
pub use test_metadata::{TestOs,TestArch,TestProfileDraft,TestProfileRecord,TestJobDraft,TestJobState,TestJobRecord,TestJobPage,TestResultRecord,TestRecovery};
pub use context_attachment::{ContextAttachmentDraft,ContextAttachmentStatus};
pub use context_metadata::{ContextCategory, ContextConfidentiality, ContextItemDraft, TokenObservation, ContextMember, ContextRevisionDraft, ContextChangeKind, ContextChange, ContextRevisionRecord};
pub use retrieval_metadata::{AttachmentMedia, DerivativeKind, AttachmentDraft, AttachmentDerivative, AttachmentSummary, AttachmentPage, RetrievalChunk, RetrievalDraft, RetrievalHead, RetrievalPage, RetrievalChunkPage};
pub use provider_metadata::{ProviderKind, BillingKind, ProviderAccountKey, ProviderAccountDraft, ProviderAccountSummary, ProviderAccountPage, CapabilityDraft, CapabilityRecord, ProviderBinding, UsageMetric, UsageDraft, UsageRecord, UsagePage};
pub use provider_sessions::{ProviderSessionState, SavedProviderSession, SavedProviderSessionPage};
pub use model_import::{GgufImportDraft,GgufManifest,ImportedGguf};
pub use ranked_retrieval::{RetrievalSearchLimits,RankedHit,RankedSelection,RankedFragment};
pub use persisted_inventory::{InstalledModelCursor,InstalledModelReference,InstalledModelPage,SavedAttachmentReference,SavedAttachmentPage};
pub use physical_cas::{CasPhysicalLimits,VerifiedBlob,CasAuditLimits,CasAudit,MAX_CAS_INLINE_BYTES};
pub use cas_retention::{CasQuotaDraft,CasVolumeQuota,CasQuotaStatus,CasRetirementCandidate,CasRetirementReceipt,CasOrphanCandidate,CasCleanupPreview,CasOrphanMark,CasOrphanState,CasOrphanStatus,CAS_ORPHAN_GRACE_MS};
pub use cas_metadata::{CasNamespace, CasObject, BlobMetadata, CasReference, CasReferencePage, CasLeaseRecord, CasLeasePage};
pub use revision_metadata::{ModelRevisionRecord, ModelRevisionPage, ModelTagTarget, ModelTagRecord, ModelTagPage, WorkspaceHead, WorkspaceSnapshot, WorkspaceRevisionRecord, WorkspaceRevisionPage};
pub use scheduled_jobs::{MissedPolicy, ScheduleRule, ScheduleArtifact, ScheduleTarget, ScheduleDraft, PlannedOccurrence, ScheduledJobSummary, ScheduledJobPage, ScheduledState, ScheduledOccurrenceSummary, ScheduledOccurrencePage};
pub use scheduled_recovery::{AttemptRecord, AttemptState, ScheduleRecoveryReport};
pub use scheduled_review::{ScheduleWindow, ScheduleWindowEntry, ScheduleTimingReview, ScheduleMissedClosure, SchedulePayloadProof};
pub use catalog::{MAX_PROJECT_NAME_BYTES, ProjectRecord, ProjectRef, WorkspaceRecord};
pub use events::{EventRecord, GuardedRecovery, RecoveryReport, RunWriter};
pub use harness_history::{HarnessHistoryScope, MAX_HARNESS_EVENTS};
pub use history::{ChatDescription, ConversationSummary, HistoryDraft, HistoryMessage, ProviderMaintenance, ProviderCompactionOutcome, ProviderCompactionReceipt, ProviderTerminalDraft, MAX_CONVERSATION_TITLE_BYTES, MAX_MESSAGE_BYTES, MessageRole};
pub use local_owner::OwnerSummary;
pub use maintenance::{
    CHECK_BATCH_LIMIT, CheckAdmission, CheckCancelReason, CheckDetailPage, CheckDispatchOutcome, CheckHistoryEvent,
    CheckHistorySource, CheckInventory, CheckJob, CheckJobDetail, CheckJobPage, CheckJobRecord,
    CheckJobState, CheckJobSummary, CheckQueueMutation, CheckQueueSnapshot, CheckWindow,
    ScheduledCheckPage, ScheduledCheckRecord,
};
pub use owner_preferences::{PreferenceScope, ResolvedPreference};
pub use product::ProductPreferences;
pub use replay_grants::{ReplayEvent, ReplayMetadata};
pub use restore_audit::{MAX_RESTORE_AUDIT_ROWS, RestoreAudit};
pub use run_sessions::RunSessionRef;
pub use sessions::{BrowserSessionScope, SessionSummary};
pub use settings::{Language, PortablePreferences, Scope, Setting, SettingKey, Theme};
pub use storage::{NATIVE_REGISTRY_DIR,CURRENT_SCHEMA_VERSION, Instance, Status, restore_new, FixtureSnapshotReceipt, LabBundleReceipt, review_fixture_snapshot, restore_reviewed_fixture, seal_reviewed_fixture_file, seal_versioned_fixture_file, review_sealed_fixture_file, review_versioned_fixture_file, restore_sealed_fixture_file, restore_versioned_fixture_file, export_versioned_fixture_bundle, review_versioned_fixture_bundle, restore_versioned_fixture_bundle};
#[cfg(target_os = "linux")]
pub use storage::{OfflineRequest, OfflineSnapshot, OfflineMemoryRow, review_existing, review_marketplace_cache};
#[cfg(target_os = "linux")]
pub use storage::offline_authority;
#[cfg(target_os = "linux")]
pub use storage::offline_providers;
#[cfg(target_os = "linux")]
pub use storage::offline_distributed;
#[cfg(target_os = "linux")]
pub use storage::offline_context;
#[cfg(all(target_os = "linux", feature = "tool-scope"))]
pub use storage::OfflineProjectReview;
pub use structured_history::{
    MAX_STRUCTURED_ARCHIVE_BYTES, StructuredArchive, StructuredArchiveKey,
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
