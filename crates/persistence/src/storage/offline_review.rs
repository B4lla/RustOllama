//! Explicit offline review of a trusted private Linux instance.
//! No IPC, migrations or logical writes. SQLite may manage WAL/SHM sidecars.
use super::{
    DATABASE, SCHEMA, connect, lease_with_create, local_uid, schema_version, validate_db_files,
    verify_schema,
};
use crate::{
    ConversationSummary, HistoryMessage, InstalledModelPage, Instance, MAX_MESSAGE_BYTES,
    PreferenceScope, ProjectRecord, ResolvedPreference, Result, SavedAttachmentPage,
    SessionSummary, SettingKey, StoreError, WorkspaceRecord,
};
use ai_domain::{ConversationId, ProjectId, SessionId, WorkspaceId};
use std::{collections::BTreeMap, path::Path};
pub mod authority;
pub mod context;
pub mod distributed;
pub mod providers;

/// Inspect only an explicitly chosen standalone cache snapshot. The owner
/// digest identifies the cache namespace; it is not F01 authentication.
/// No create, refresh, writes, installed state, or credential authority.
pub async fn review_marketplace_cache(
    path: &Path,
    owner: [u8; 32],
    kind: crate::marketplace_cache::Kind,
) -> Result<Option<crate::marketplace_cache::Snapshot>> {
    use crate::marketplace_cache::{Cache, Error as CacheError};
    use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
    use std::{fs, time::Duration};
    const MAX_FILE: u64 = 32 * 1024 * 1024;
    fn error(e: CacheError) -> StoreError {
        match e {
            CacheError::Denied => StoreError::OwnerBinding,
            CacheError::Sql(e) => StoreError::Sql(e),
            _ => StoreError::Integrity,
        }
    }
    if !path.is_absolute() || owner == [0; 32] {
        return Err(StoreError::UnsafePath);
    }
    let parent = path.parent().ok_or(StoreError::UnsafePath)?;
    super::private_directory(parent)?;
    super::require_no_companions(path)?;
    if !super::regular_if_exists(path)? {
        return Err(StoreError::MissingDatabase);
    }
    if fs::metadata(path)?.len() > MAX_FILE {
        return Err(StoreError::Integrity);
    }
    let before = super::source_stamp(&fs::symlink_metadata(path)?)?;
    let opts = SqliteConnectOptions::new()
        .filename(path)
        .read_only(true)
        .create_if_missing(false)
        .foreign_keys(true)
        .busy_timeout(Duration::from_secs(2));
    let mut conn = SqliteConnection::connect_with(&opts).await?;
    let objects:Vec<(String,String)>=sqlx::query_as("SELECT type,name FROM sqlite_schema WHERE name NOT LIKE 'sqlite_%' ORDER BY type,name LIMIT 3")
        .fetch_all(&mut conn).await?;
    if objects
        != vec![
            ("table".to_owned(), "f17_cache".to_owned()),
            ("table".to_owned(), "f17_cache_meta".to_owned()),
        ]
    {
        conn.close().await?;
        return Err(StoreError::Integrity);
    }
    let mut cache = Cache::open(conn, owner).await.map_err(error)?;
    let result = cache.load(owner, kind).await.map_err(error);
    cache.close().await.map_err(error)?;
    super::require_no_companions(path)?;
    if super::source_stamp(&fs::symlink_metadata(path)?)? != before {
        return Err(StoreError::SourceChanged);
    }
    result
}
#[derive(Clone)]
pub enum OfflineRequest {
    Chat {
        chat: ConversationId,
        after: u64,
    },
    Conversations {
        after: Option<ConversationId>,
    },
    ProjectConversations {
        project: ProjectId,
        after: Option<ConversationId>,
    },
    Library {
        workspace: WorkspaceId,
    },
    Workspaces {
        after: Option<WorkspaceId>,
    },
    Projects {
        workspace: WorkspaceId,
        after: Option<ProjectId>,
    },
    Sessions {
        after: Option<SessionId>,
    },
    Authority {
        chat: ConversationId,
        query: authority::Query,
    },
    Providers {
        query: providers::Query,
    },
    Nodes {
        query: distributed::NodeQuery,
    },
    Delegation {
        chat: ConversationId,
        query: distributed::DelegationQuery,
    },
    Extensions {
        scope: PreferenceScope,
        after: Option<String>,
    },
    TestJobs {
        project: ProjectId,
        after: Option<String>,
    },
    ProjectRoots {
        project: ProjectId,
        after: Option<String>,
    },
    SnapshotLeases {
        workspace: WorkspaceId,
        after: Option<String>,
    },
    PatchBundles {
        workspace: WorkspaceId,
        after: Option<String>,
    },
    SavedAttachments {
        scope: PreferenceScope,
        after: Option<String>,
    },
    InstalledModels {
        after: Option<crate::InstalledModelCursor>,
    },
    Context {
        session: SessionId,
        revision: Option<u64>,
        offset: usize,
    },
    ProjectMemory {
        project: ProjectId,
        consent: Option<u64>,
        after: Option<String>,
    },
    Preferences {
        scope: PreferenceScope,
    },
}
/// Redacted memory row: does not carry the content artifact or evidence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OfflineMemoryRow {
    pub id: String,
    pub revision: u64,
    pub kind: crate::MemoryKind,
    pub pinned: bool,
    pub recorded_ms: u64,
    pub expires_ms: Option<u64>,
}
// No Debug: messages may contain private content.
pub enum OfflineSnapshot {
    Chat {
        chat: ConversationId,
        after: u64,
        conversations: Vec<ConversationSummary>,
        titles: BTreeMap<String, String>,
        messages: Vec<HistoryMessage>,
        next: Option<u64>,
    },
    Conversations {
        after: Option<ConversationId>,
        records: Vec<ConversationSummary>,
        titles: BTreeMap<String, String>,
        next: Option<ConversationId>,
    },
    ProjectConversations {
        project: ProjectId,
        workspace: WorkspaceId,
        records: Vec<ConversationSummary>,
        titles: BTreeMap<String, String>,
        next: Option<ConversationId>,
    },
    Library {
        workspace: WorkspaceId,
        workspaces: Vec<WorkspaceRecord>,
        projects: Vec<ProjectRecord>,
        names: BTreeMap<String, String>,
        models: InstalledModelPage,
        attachments: SavedAttachmentPage,
    },
    Workspaces {
        after: Option<WorkspaceId>,
        records: Vec<WorkspaceRecord>,
        next: Option<WorkspaceId>,
    },
    Projects {
        workspace: WorkspaceId,
        after: Option<ProjectId>,
        records: Vec<ProjectRecord>,
        names: BTreeMap<String, String>,
        next: Option<ProjectId>,
    },
    Sessions {
        after: Option<SessionId>,
        records: Vec<SessionSummary>,
        next: Option<SessionId>,
    },
    Authority {
        chat: ConversationId,
        view: authority::View,
    },
    Providers {
        view: providers::View,
    },
    Nodes {
        view: distributed::NodeView,
    },
    Delegation {
        chat: ConversationId,
        view: distributed::DelegationView,
    },
    Extensions {
        scope: PreferenceScope,
        page: crate::ExtensionPage,
    },
    TestJobs {
        project: ProjectId,
        page: crate::TestJobPage,
    },
    ProjectRoots {
        project: ProjectId,
        records: Vec<(String, u64, bool, u64)>,
        next: Option<String>,
    },
    SnapshotLeases {
        workspace: WorkspaceId,
        page: crate::SnapshotPage,
        observed_ms: u64,
    },
    PatchBundles {
        workspace: WorkspaceId,
        page: crate::PatchPage,
    },
    SavedAttachments {
        scope: PreferenceScope,
        page: SavedAttachmentPage,
    },
    InstalledModels {
        page: InstalledModelPage,
    },
    Context {
        view: context::View,
    },
    ProjectMemory {
        project: ProjectId,
        consent: Option<crate::MemoryConsent>,
        observed_ms: u64,
        records: Vec<OfflineMemoryRow>,
        next: Option<String>,
    },
    Preferences {
        scope: PreferenceScope,
        theme: Option<ResolvedPreference>,
        language: Option<ResolvedPreference>,
    },
}
// Only presentation metadata for IDs already resolved under this lease.
fn valid_label(s: &str) -> bool {
    !s.is_empty() && s.len() <= 256 && s.trim_matches(' ') == s && !s.chars().any(char::is_control)
}
async fn titles<'a>(
    db: &Instance,
    uid: u32,
    ids: impl IntoIterator<Item = &'a str>,
) -> Result<BTreeMap<String, String>> {
    let mut result = BTreeMap::new();
    for id in ids {
        let row:Option<String>=sqlx::query_scalar("SELECT t.title FROM conversation_title t JOIN local_owner l USING(owner_id) JOIN conversation c USING(owner_id,conversation_id) WHERE l.singleton=1 AND l.linux_uid=? AND t.conversation_id=? AND c.deleted_ms IS NULL")
            .bind(i64::from(uid)).bind(id).fetch_optional(&db.pool).await?;
        if let Some(v) = row {
            if !valid_label(&v) {
                return Err(StoreError::Integrity);
            }
            result.insert(id.to_owned(), v);
        }
    }
    Ok(result)
}
fn names(rows: &[ProjectRecord]) -> BTreeMap<String, String> {
    rows.iter()
        .filter(|r| r.display_name != r.id.as_str())
        .map(|r| (r.id.as_str().to_owned(), r.display_name.clone()))
        .collect()
}
fn page_titles(rows: &[ConversationSummary]) -> BTreeMap<String, String> {
    rows.iter()
        .filter_map(|r| {
            r.title
                .as_ref()
                .map(|t| (r.id.as_str().to_owned(), t.clone()))
        })
        .collect()
}
/// Kernel UID, existing exclusive cooperative lease, no caller-supplied UID
/// or writable Instance returned. This is not app authentication.
pub async fn review_existing(dir: &Path, request: OfflineRequest) -> Result<OfflineSnapshot> {
    if !dir.is_absolute() {
        return Err(StoreError::UnsafePath);
    }
    let lease = lease_with_create(dir, false)?;
    if !validate_db_files(dir)? {
        return Err(StoreError::MissingDatabase);
    }
    let uid = local_uid()?;
    let pool = connect(&dir.join(DATABASE), true).await?;
    let db = Instance {
        pool,
        _lease: lease,
        directory: dir.to_owned(),
    };
    let result=async{
        let version=schema_version(&db.pool).await?;
        if version!=SCHEMA{return Err(StoreError::UnsupportedSchema(version));}
        verify_schema(&db.pool).await?;
        let bound:Option<i64>=sqlx::query_scalar("SELECT linux_uid FROM local_owner WHERE singleton=1")
            .fetch_optional(&db.pool).await?;
        if bound!=Some(i64::from(uid)){return Err(StoreError::OwnerBinding);}
        match request{
            OfflineRequest::Chat{chat,after}=>{
                let conversations=db.list_conversations(uid,None,16).await?;
                let exists:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM local_owner l JOIN conversation c ON c.owner_id=l.owner_id WHERE l.singleton=1 AND l.linux_uid=?1 AND c.conversation_id=?2 AND c.deleted_ms IS NULL)")
                    .bind(i64::from(uid)).bind(chat.as_str()).fetch_one(&db.pool).await?;
                if exists!=1{return Err(StoreError::HistoryUnavailable);}
                let mut messages=db.read_messages(uid,&chat,after,5).await?;
                if messages.iter().any(|m|m.body.is_empty()||m.body.len()>MAX_MESSAGE_BYTES||m.sequence<=after)
                    ||messages.windows(2).any(|p|p[0].sequence>=p[1].sequence){return Err(StoreError::Integrity);}
                let next=if messages.len()>4{messages.truncate(4);messages.last().map(|m|m.sequence)}else{None};
                let mut titles=page_titles(&conversations);
                if !conversations.iter().any(|r|r.id==chat){titles.extend(self::titles(&db,uid,std::iter::once(chat.as_str())).await?);}
                Ok(OfflineSnapshot::Chat{chat,after,conversations,titles,messages,next})
            }
            OfflineRequest::Conversations{after}=>{
                let mut records=db.list_conversations(uid,after.as_ref(),16).await?;
                if records.len()>16||records.windows(2).any(|p|p[0].id.as_str()>=p[1].id.as_str())
                    ||records.first().is_some_and(|r|after.as_ref().is_some_and(|a|r.id.as_str()<=a.as_str())){
                    return Err(StoreError::Integrity);
                }
                // Read one lookahead within the existing F01 limit of 16.
                let next=if records.len()>15{records.truncate(15);records.last().map(|r|r.id.clone())}else{None};
                let titles=page_titles(&records);
                Ok(OfflineSnapshot::Conversations{after,records,titles,next})
            }
            OfflineRequest::ProjectConversations{project,after}=>{
                let workspace:String=sqlx::query_scalar("SELECT p.workspace_id FROM local_owner l JOIN owner_project p USING(owner_id)
                    JOIN owner_workspace w USING(owner_id,workspace_id) WHERE l.singleton=1 AND l.linux_uid=? AND p.project_id=? AND p.retired=0 AND w.retired=0")
                    .bind(i64::from(uid)).bind(project.as_str()).fetch_optional(&db.pool).await?.ok_or(StoreError::CatalogUnavailable)?;
                let workspace=WorkspaceId::parse(&workspace).map_err(|_|StoreError::Integrity)?;
                let mut records=db.list_project_conversations(uid,&project,after.as_ref(),16).await?;
                if records.len()>16||records.windows(2).any(|p|p[0].id.as_str()>=p[1].id.as_str())
                    ||records.first().is_some_and(|r|after.as_ref().is_some_and(|a|r.id.as_str()<=a.as_str())){return Err(StoreError::Integrity);}
                let next=if records.len()>15{records.truncate(15);records.last().map(|r|r.id.clone())}else{None};
                let titles=page_titles(&records);
                Ok(OfflineSnapshot::ProjectConversations{project,workspace,records,titles,next})
            }
            OfflineRequest::Library{workspace}=>{
                let workspaces=db.list_workspaces(uid,None,16).await?;
                let exists:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM local_owner l JOIN owner_workspace w ON w.owner_id=l.owner_id WHERE l.singleton=1 AND l.linux_uid=?1 AND w.workspace_id=?2)")
                    .bind(i64::from(uid)).bind(workspace.as_str()).fetch_one(&db.pool).await?;
                if exists!=1{return Err(StoreError::CatalogUnavailable);}
                let projects=db.list_projects(uid,&workspace,None,16).await?;
                if projects.iter().any(|p|p.workspace!=workspace){return Err(StoreError::Integrity);}
                let names=names(&projects);
                let models=db.list_installed_model_references(uid,None,16).await?;
                let attachments=db.list_saved_attachment_references(uid,&PreferenceScope::Workspace(workspace.clone()),None,16).await?;
                Ok(OfflineSnapshot::Library{workspace,workspaces,projects,names,models,attachments})
            }
            OfflineRequest::Workspaces{after}=>{
                let mut records=db.list_workspaces(uid,after.as_ref(),16).await?;
                if records.len()>16||records.windows(2).any(|p|p[0].id.as_str()>=p[1].id.as_str())
                    ||records.first().is_some_and(|r|after.as_ref().is_some_and(|a|r.id.as_str()<=a.as_str())){
                    return Err(StoreError::Integrity);
                }
                let next=if records.len()>15{records.truncate(15);records.last().map(|r|r.id.clone())}else{None};
                Ok(OfflineSnapshot::Workspaces{after,records,next})
            }
            OfflineRequest::Projects{workspace,after}=>{
                let exists:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM local_owner l JOIN owner_workspace w ON w.owner_id=l.owner_id WHERE l.singleton=1 AND l.linux_uid=?1 AND w.workspace_id=?2)")
                    .bind(i64::from(uid)).bind(workspace.as_str()).fetch_one(&db.pool).await?;
                if exists!=1{return Err(StoreError::CatalogUnavailable);}
                let mut records=db.list_projects(uid,&workspace,after.as_ref(),16).await?;
                if records.len()>16||records.iter().any(|r|r.workspace!=workspace)
                    ||records.windows(2).any(|p|p[0].id.as_str()>=p[1].id.as_str())
                    ||records.first().is_some_and(|r|after.as_ref().is_some_and(|a|r.id.as_str()<=a.as_str())){
                    return Err(StoreError::Integrity);
                }
                let next=if records.len()>15{records.truncate(15);records.last().map(|r|r.id.clone())}else{None};
                let names=names(&records);
                Ok(OfflineSnapshot::Projects{workspace,after,records,names,next})
            }
            OfflineRequest::Sessions{after}=>{
                let mut records=db.list_sessions(uid,after.as_ref(),16).await?;
                if records.len()>16||records.iter().any(|r|r.closed_ms.is_some_and(|t|t<r.created_ms))
                    ||records.windows(2).any(|p|p[0].id.as_str()>=p[1].id.as_str())
                    ||records.first().is_some_and(|r|after.as_ref().is_some_and(|a|r.id.as_str()<=a.as_str())){
                    return Err(StoreError::Integrity);
                }
                let next=if records.len()>15{records.truncate(15);records.last().map(|r|r.id.clone())}else{None};
                Ok(OfflineSnapshot::Sessions{after,records,next})
            }
            OfflineRequest::Providers{query}=>Ok(OfflineSnapshot::Providers{view:providers::read(&db,uid,query).await?}),
            OfflineRequest::Nodes{query}=>Ok(OfflineSnapshot::Nodes{view:distributed::nodes(&db,uid,query).await?}),
            OfflineRequest::Delegation{chat,query}=>{let view=distributed::delegation(&db,uid,&chat,query).await?;Ok(OfflineSnapshot::Delegation{chat,view})},
            OfflineRequest::Authority{chat,query}=>{
                let view=authority::read(&db,uid,&chat,query).await?;
                Ok(OfflineSnapshot::Authority{chat,view})
            }
            OfflineRequest::Extensions{scope,after}=>{
                let page=db.list_extensions(uid,&scope,after.as_deref(),15).await?;
                Ok(OfflineSnapshot::Extensions{scope,page})
            }
            OfflineRequest::ProjectRoots{project,after}=>{
                let page=db.list_project_roots(uid,&project,after.as_deref(),15).await?;
                Ok(OfflineSnapshot::ProjectRoots{project,records:page.records.into_iter().map(|r|(r.id,r.revision,r.retired,r.recorded_ms)).collect(),next:page.next})
            }
            OfflineRequest::SnapshotLeases{workspace,after}=>{
                let observed_ms=u64::try_from(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
                    .map_err(|_|StoreError::Integrity)?.as_millis()).map_err(|_|StoreError::IntegerRange)?;
                let page=db.list_snapshot_leases(uid,&workspace,after.as_deref(),15).await?;
                Ok(OfflineSnapshot::SnapshotLeases{workspace,page,observed_ms})
            }
            OfflineRequest::PatchBundles{workspace,after}=>{
                let page=db.list_patch_bundles(uid,&workspace,after.as_deref(),15).await?;
                Ok(OfflineSnapshot::PatchBundles{workspace,page})
            }
            OfflineRequest::SavedAttachments{scope,after}=>{
                let page=db.list_saved_attachment_references(uid,&scope,after.as_deref(),15).await?;
                Ok(OfflineSnapshot::SavedAttachments{scope,page})
            }
            OfflineRequest::Context{session,revision,offset}=>Ok(OfflineSnapshot::Context{view:context::read(&db,uid,session,revision,offset).await?}),
            OfflineRequest::InstalledModels{after}=>{
                let page=db.list_installed_model_references(uid,after.as_ref(),15).await?;
                Ok(OfflineSnapshot::InstalledModels{page})
            }
            OfflineRequest::TestJobs{project,after}=>{
                let page=db.list_test_jobs(uid,&project,after.as_deref(),15).await?;
                Ok(OfflineSnapshot::TestJobs{project,page})
            }
            OfflineRequest::ProjectMemory{project,consent:expected,after}=>{
                use std::time::{SystemTime,UNIX_EPOCH};
                if expected.is_some()!=after.is_some(){return Err(StoreError::InvalidCatalogPage);}
                let observed_ms=u64::try_from(SystemTime::now().duration_since(UNIX_EPOCH)
                    .map_err(|_|StoreError::MemoryTransition)?.as_millis()).map_err(|_|StoreError::IntegerRange)?;
                let consent=db.current_project_memory_consent(uid,&project).await?;
                if let Some(expected)=expected{
                    if !consent.as_ref().is_some_and(|c|c.revision==expected&&c.enabled&&c.recorded_ms<=observed_ms){
                        return Err(StoreError::SourceChanged);
                    }
                }
                let (records,next)=if let Some(c)=consent.as_ref().filter(|c|c.enabled&&c.recorded_ms<=observed_ms){
                    let page=db.list_project_memory(uid,&project,c.revision,observed_ms,after.as_deref(),15).await?;
                    (page.records.into_iter().map(|r|OfflineMemoryRow{id:r.id,revision:r.revision,kind:r.kind,pinned:r.pinned,
                        recorded_ms:r.recorded_ms,expires_ms:r.expires_ms}).collect(),page.next)
                }else{(Vec::new(),None)};
                Ok(OfflineSnapshot::ProjectMemory{project,consent,observed_ms,records,next})
            }
            OfflineRequest::Preferences{scope}=>{
                let theme=db.resolve_owner_preference(uid,&scope,SettingKey::Theme).await?;
                let language=db.resolve_owner_preference(uid,&scope,SettingKey::Language).await?;
                Ok(OfflineSnapshot::Preferences{scope,theme,language})
            }
        }
    }.await;
    db.close().await;
    result
}
/// Holds the existing F01 lease while a standalone project is observed.
/// No writable Instance, caller-provided UID, dispatch grant or root binding
/// is exposed. The read-only connection can manage SQLite sidecars.
#[cfg(feature = "tool-scope")]
pub struct OfflineProjectReview {
    db: Instance,
    uid: u32,
    scope: ai_tool_broker::Scope,
}

#[cfg(feature = "tool-scope")]
impl OfflineProjectReview {
    pub async fn open(dir: &Path, project: &ai_domain::ProjectId) -> Result<Self> {
        if !dir.is_absolute() {
            return Err(StoreError::UnsafePath);
        }
        let lease = lease_with_create(dir, false)?;
        if !validate_db_files(dir)? {
            return Err(StoreError::MissingDatabase);
        }
        let uid = local_uid()?;
        let pool = connect(&dir.join(DATABASE), true).await?;
        let db = Instance {
            pool,
            _lease: lease,
            directory: dir.to_owned(),
        };
        let checked = async {
            let version = schema_version(&db.pool).await?;
            if version != SCHEMA {
                return Err(StoreError::UnsupportedSchema(version));
            }
            verify_schema(&db.pool).await?;
            db.live_scheduler_scope(uid, project)
                .await?
                .ok_or(StoreError::CatalogUnavailable)
        }
        .await;
        match checked {
            Ok(scope) => Ok(Self { db, uid, scope }),
            Err(error) => {
                db.close().await;
                Err(error)
            }
        }
    }

    /// Same existing-only lease, but resolve the live conversation and its
    /// active project from the authenticated local principal.
    pub async fn open_conversation(dir: &Path, chat: &ConversationId) -> Result<Self> {
        if !dir.is_absolute() {
            return Err(StoreError::UnsafePath);
        }
        let lease = lease_with_create(dir, false)?;
        if !validate_db_files(dir)? {
            return Err(StoreError::MissingDatabase);
        }
        let uid = local_uid()?;
        let pool = connect(&dir.join(DATABASE), true).await?;
        let db = Instance {
            pool,
            _lease: lease,
            directory: dir.to_owned(),
        };
        let checked = async {
            let version = schema_version(&db.pool).await?;
            if version != SCHEMA {
                return Err(StoreError::UnsupportedSchema(version));
            }
            verify_schema(&db.pool).await?;
            db.live_tool_scope(uid, chat)
                .await?
                .ok_or(StoreError::CatalogUnavailable)
        }
        .await;
        match checked {
            Ok(scope) => Ok(Self { db, uid, scope }),
            Err(error) => {
                db.close().await;
                Err(error)
            }
        }
    }

    pub fn scope(&self) -> &ai_tool_broker::Scope {
        &self.scope
    }

    /// Recheck the live catalog before releasing the lease; the caller must
    /// discard any observation when this fails.
    pub async fn finish(self) -> Result<()> {
        let checked = if self.scope.conversation.is_some() {
            self.db.verify_live_tool_scope(self.uid, &self.scope).await
        } else {
            self.db
                .verify_live_scheduler_scope(self.uid, &self.scope)
                .await
        };
        self.db.close().await;
        checked
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{MessageRole, Setting, Theme};
    use ai_domain::{MessageId, OwnerId, ProjectId};
    use std::{fs, os::unix::fs::PermissionsExt};
    fn private() -> Result<tempfile::TempDir> {
        let dir = tempfile::tempdir()?;
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
        Ok(dir)
    }
    fn workspace() -> Result<WorkspaceId> {
        WorkspaceId::parse("w").map_err(|_| StoreError::Integrity)
    }
    #[tokio::test]
    async fn context_review_preserves_revision_and_never_assumes_idle() -> Result<()> {
        use crate::{
            BlobMetadata, CasNamespace, CasObject, CompactionMode, CompactionPolicyDraft,
            CompactionReadiness, ContextCategory, ContextConfidentiality, ContextItemDraft,
            ContextMember, ContextRenderBinding, ContextRevisionDraft, ScheduleArtifact,
            TokenObservation,
        };
        let dir = private()?;
        let mut db = Instance::initialize(dir.path()).await?;
        let uid = local_uid()?;
        let owner = OwnerId::parse("owner").map_err(|_| StoreError::Integrity)?;
        let chat = ConversationId::parse("chat").map_err(|_| StoreError::Integrity)?;
        let session = SessionId::parse("s").map_err(|_| StoreError::Integrity)?;
        let other = SessionId::parse("other").map_err(|_| StoreError::Integrity)?;
        db.bind_local_owner(uid, &owner).await?;
        db.create_conversation(uid, &chat, 100).await?;
        db.create_session(uid, &session, &chat, 101).await?;
        db.create_session(uid, &other, &chat, 101).await?;
        let h = [7; 32];
        let scope = PreferenceScope::Session(session.clone());
        let mut members = Vec::new();
        for i in 0..17 {
            let id = format!("item-{i:02}");
            db.record_cas_reference(
                uid,
                &scope,
                &CasObject {
                    namespace: CasNamespace::Artifact,
                    id: id.clone(),
                },
                BlobMetadata {
                    hash: h,
                    bytes: 10,
                    committed_ms: 102,
                },
                102,
                false,
            )
            .await?;
            db.record_context_item(
                uid,
                &session,
                &ContextItemDraft {
                    id: id.clone(),
                    origin_ref: "private-origin".into(),
                    category: ContextCategory::History,
                    content: ScheduleArtifact {
                        id: id.clone(),
                        hash: h,
                    },
                    bytes: 10,
                    confidentiality: ContextConfidentiality::LocalOnly,
                    critical: false,
                    summary_sources: vec![],
                },
                103,
            )
            .await?;
            members.push(ContextMember {
                id,
                pinned: false,
                tokens: TokenObservation::Unknown,
            });
        }
        let draft = ContextRevisionDraft {
            snapshot_hash: h,
            model_hash: h,
            tokenizer_hash: h,
            template_tools_hash: h,
            window_tokens: 1000,
            output_reserve: 100,
            margin: 10,
            members,
            prompt_hash: h,
            total_tokens: TokenObservation::Measured(800),
            evidence_ref: "private-evidence".into(),
        };
        db.append_context_revision(uid, &session, 0, &draft, None, 104)
            .await?;
        db.record_compaction_policy(
            uid,
            &session,
            0,
            &CompactionPolicyDraft {
                binding: ContextRenderBinding {
                    model_hash: h,
                    tokenizer_hash: h,
                    template_tools_hash: h,
                },
                account: None,
                mode: CompactionMode::Percent(75),
                cooldown_ms: 10,
                min_reduction_percent: 15,
                max_attempts: 2,
            },
            105,
        )
        .await?;
        db.close().await;
        let OfflineSnapshot::Context { view } = review_existing(
            dir.path(),
            OfflineRequest::Context {
                session: session.clone(),
                revision: None,
                offset: 0,
            },
        )
        .await?
        else {
            return Err(StoreError::Integrity);
        };
        let r = view.revision.ok_or(StoreError::Integrity)?;
        assert_eq!(r.revision, 1);
        assert!(r.latest);
        assert_eq!(r.available_tokens, 890);
        assert_eq!(r.total_tokens, TokenObservation::Measured(800));
        assert_eq!(r.members.len(), 15);
        assert_eq!(r.next, Some(15));
        assert_eq!(r.member_count, 17);
        assert_eq!(
            view.assessment.ok_or(StoreError::Integrity)?.readiness,
            CompactionReadiness::Busy
        );
        let mut db = Instance::open(dir.path()).await?;
        db.append_context_revision(uid, &session, 1, &draft, None, 106)
            .await?;
        db.close().await;
        let OfflineSnapshot::Context { view } = review_existing(
            dir.path(),
            OfflineRequest::Context {
                session: session.clone(),
                revision: Some(1),
                offset: 15,
            },
        )
        .await?
        else {
            return Err(StoreError::Integrity);
        };
        let r = view.revision.ok_or(StoreError::Integrity)?;
        assert_eq!(r.revision, 1);
        assert!(!r.latest);
        assert_eq!(r.members.len(), 2);
        assert!(r.next.is_none());
        assert!(view.assessment.is_none());
        assert!(!format!("{r:?}").contains("private-origin"));
        let OfflineSnapshot::Context { view } = review_existing(
            dir.path(),
            OfflineRequest::Context {
                session: other.clone(),
                revision: None,
                offset: 0,
            },
        )
        .await?
        else {
            return Err(StoreError::Integrity);
        };
        assert!(view.revision.is_none());
        assert!(view.policy.is_none());
        assert!(
            review_existing(
                dir.path(),
                OfflineRequest::Context {
                    session: other,
                    revision: Some(1),
                    offset: 0
                }
            )
            .await
            .is_err()
        );
        assert!(
            review_existing(
                dir.path(),
                OfflineRequest::Context {
                    session,
                    revision: None,
                    offset: 15
                }
            )
            .await
            .is_err()
        );
        Ok(())
    }
    #[tokio::test]
    async fn sync_review_redacts_roots_and_preserves_exact_workspace() -> Result<()> {
        use crate::RootDraft;
        let dir = private()?;
        let mut db = Instance::initialize(dir.path()).await?;
        let uid = local_uid()?;
        let owner = OwnerId::parse("owner").map_err(|_| StoreError::Integrity)?;
        let w = workspace()?;
        let p = ProjectId::parse("p").map_err(|_| StoreError::Integrity)?;
        let other = ProjectId::parse("other").map_err(|_| StoreError::Integrity)?;
        db.bind_local_owner(uid, &owner).await?;
        db.create_workspace(uid, &w).await?;
        db.create_project(uid, &p, &w).await?;
        db.create_project(uid, &other, &w).await?;
        for i in 0..17 {
            let mut r = RootDraft {
                id: format!("root-{i:02}"),
                identity_hash: [7; 32],
                policy_hash: [8; 32],
                review_ref: "private-review".into(),
                retired: false,
            };
            db.append_project_root(uid, &p, 0, &r, 100).await?;
            if i == 0 {
                r.retired = true;
                db.append_project_root(uid, &p, 1, &r, 101).await?;
            }
        }
        db.close().await;
        let OfflineSnapshot::ProjectRoots {
            project,
            records,
            next: Some(cursor),
        } = review_existing(
            dir.path(),
            OfflineRequest::ProjectRoots {
                project: p.clone(),
                after: None,
            },
        )
        .await?
        else {
            return Err(StoreError::Integrity);
        };
        assert_eq!(project, p);
        assert_eq!(records.len(), 15);
        assert_eq!(records[0], ("root-00".into(), 2, true, 101));
        assert_eq!(cursor, "root-14");
        assert!(!format!("{records:?}").contains("private-review"));
        let OfflineSnapshot::ProjectRoots { records, next, .. } = review_existing(
            dir.path(),
            OfflineRequest::ProjectRoots {
                project: p,
                after: Some(cursor),
            },
        )
        .await?
        else {
            return Err(StoreError::Integrity);
        };
        assert_eq!(records.len(), 2);
        assert!(next.is_none());
        let OfflineSnapshot::ProjectRoots { records, .. } = review_existing(
            dir.path(),
            OfflineRequest::ProjectRoots {
                project: other,
                after: None,
            },
        )
        .await?
        else {
            return Err(StoreError::Integrity);
        };
        assert!(records.is_empty());
        let OfflineSnapshot::SnapshotLeases {
            workspace, page, ..
        } = review_existing(
            dir.path(),
            OfflineRequest::SnapshotLeases {
                workspace: w.clone(),
                after: None,
            },
        )
        .await?
        else {
            return Err(StoreError::Integrity);
        };
        assert_eq!(workspace, w);
        assert!(page.records.is_empty());
        let OfflineSnapshot::PatchBundles { workspace, page } = review_existing(
            dir.path(),
            OfflineRequest::PatchBundles {
                workspace: w.clone(),
                after: None,
            },
        )
        .await?
        else {
            return Err(StoreError::Integrity);
        };
        assert_eq!(workspace, w);
        assert!(page.records.is_empty());
        let missing = WorkspaceId::parse("missing").map_err(|_| StoreError::Integrity)?;
        assert!(
            review_existing(
                dir.path(),
                OfflineRequest::SnapshotLeases {
                    workspace: missing,
                    after: None
                }
            )
            .await
            .is_err()
        );
        Ok(())
    }
    #[tokio::test]
    async fn distributed_review_fences_node_epochs_and_chat_scope() -> Result<()> {
        use distributed::{DelegationQuery, DelegationView, NodeQuery, NodeView};
        let dir = private()?;
        let mut db = Instance::initialize(dir.path()).await?;
        let uid = local_uid()?;
        let owner = OwnerId::parse("owner").map_err(|_| StoreError::Integrity)?;
        db.bind_local_owner(uid, &owner).await?;
        let h = [7; 32];
        for i in 0..17 {
            db.record_node_epoch(uid, &format!("node-{i:02}"), 0, h, "review", 100, 200)
                .await?;
        }
        let chat = ConversationId::parse("chat").map_err(|_| StoreError::Integrity)?;
        db.create_conversation(uid, &chat, 1).await?;
        db.close().await;
        let OfflineSnapshot::Nodes {
            view:
                NodeView::Catalog {
                    rows,
                    next: Some(cursor),
                    ..
                },
        } = review_existing(
            dir.path(),
            OfflineRequest::Nodes {
                query: NodeQuery::Catalog { after: None },
            },
        )
        .await?
        else {
            return Err(StoreError::Integrity);
        };
        assert_eq!(rows.len(), 15);
        assert_eq!(cursor, "node-14");
        let key = rows[0].key.clone();
        let OfflineSnapshot::Nodes {
            view: NodeView::Catalog { rows, next, .. },
        } = review_existing(
            dir.path(),
            OfflineRequest::Nodes {
                query: NodeQuery::Catalog {
                    after: Some(cursor),
                },
            },
        )
        .await?
        else {
            return Err(StoreError::Integrity);
        };
        assert_eq!(rows.len(), 2);
        assert!(next.is_none());
        let OfflineSnapshot::Nodes {
            view:
                NodeView::Detail {
                    inventory,
                    reservations,
                    ..
                },
        } = review_existing(
            dir.path(),
            OfflineRequest::Nodes {
                query: NodeQuery::Detail {
                    key: key.clone(),
                    after: None,
                },
            },
        )
        .await?
        else {
            return Err(StoreError::Integrity);
        };
        assert!(inventory.is_none());
        assert!(reservations.is_empty());
        let mut db = Instance::open(dir.path()).await?;
        db.revoke_node_epoch(uid, &key, 150).await?;
        db.record_node_epoch(uid, &key.id, 1, h, "review", 201, 300)
            .await?;
        db.close().await;
        assert!(matches!(
            review_existing(
                dir.path(),
                OfflineRequest::Nodes {
                    query: NodeQuery::Detail { key, after: None }
                }
            )
            .await,
            Err(StoreError::SourceChanged)
        ));
        let OfflineSnapshot::Delegation {
            view: DelegationView::Catalog { rows, .. },
            ..
        } = review_existing(
            dir.path(),
            OfflineRequest::Delegation {
                chat: chat.clone(),
                query: DelegationQuery::Catalog { after: None },
            },
        )
        .await?
        else {
            return Err(StoreError::Integrity);
        };
        assert!(rows.is_empty());
        let missing = ConversationId::parse("missing").map_err(|_| StoreError::Integrity)?;
        assert!(matches!(
            review_existing(
                dir.path(),
                OfflineRequest::Delegation {
                    chat: missing,
                    query: DelegationQuery::Catalog { after: None }
                }
            )
            .await,
            Err(StoreError::HistoryUnavailable)
        ));
        Ok(())
    }
    #[tokio::test]
    async fn project_metadata_review_keeps_scope_and_memory_epoch() -> Result<()> {
        use crate::{
            BlobMetadata, CasNamespace, CasObject, MemoryKind, ProjectMemoryDraft,
            ScheduleArtifact, TestArch, TestJobDraft, TestJobState, TestOs, TestProfileDraft,
        };
        let dir = private()?;
        let mut db = Instance::initialize(dir.path()).await?;
        let uid = local_uid()?;
        let owner = OwnerId::parse("owner").map_err(|_| StoreError::Integrity)?;
        let w = workspace()?;
        let p = ProjectId::parse("p").map_err(|_| StoreError::Integrity)?;
        let other = ProjectId::parse("other").map_err(|_| StoreError::Integrity)?;
        db.bind_local_owner(uid, &owner).await?;
        db.create_workspace(uid, &w).await?;
        db.create_project(uid, &p, &w).await?;
        db.create_project(uid, &other, &w).await?;
        let ps = PreferenceScope::Project(p.clone());
        let ws = PreferenceScope::Workspace(w.clone());
        let h = [7; 32];
        for (scope, namespace, id) in [
            (&ws, CasNamespace::Revision, "manifest"),
            (&ps, CasNamespace::Artifact, "profile"),
            (&ps, CasNamespace::Artifact, "memory-content"),
        ] {
            db.record_cas_reference(
                uid,
                scope,
                &CasObject {
                    namespace,
                    id: id.into(),
                },
                BlobMetadata {
                    hash: h,
                    bytes: 10,
                    committed_ms: 100,
                },
                100,
                false,
            )
            .await?;
        }
        db.append_workspace_revision(
            uid,
            &w,
            None,
            "r1",
            false,
            &ScheduleArtifact {
                id: "manifest".into(),
                hash: h,
            },
            101,
        )
        .await?;
        db.append_test_profile(
            uid,
            &p,
            0,
            &TestProfileDraft {
                id: "profile".into(),
                profile: ScheduleArtifact {
                    id: "profile".into(),
                    hash: h,
                },
                policy_hash: h,
                review_ref: "review".into(),
                os: TestOs::Linux,
                arch: TestArch::X86_64,
                timeout_ms: 100,
            },
            102,
        )
        .await?;
        for i in 0..17 {
            db.record_test_job(
                uid,
                &p,
                &TestJobDraft {
                    id: format!("test-{i:02}"),
                    profile_id: "profile".into(),
                    profile_revision: 1,
                    workspace: w.clone(),
                    revision_id: "r1".into(),
                    idempotency_key: format!("key-{i:02}"),
                    deadline_ms: 170,
                },
                103,
            )
            .await?;
        }
        db.cancel_test_draft(uid, &p, "test-00", 104).await?;
        db.set_project_memory_consent(uid, &p, 0, true, "actor", 105)
            .await?;
        for i in 0..17 {
            db.append_project_memory(
                uid,
                &p,
                1,
                0,
                &ProjectMemoryDraft {
                    id: format!("mem-{i:02}"),
                    kind: MemoryKind::Reference,
                    content: ScheduleArtifact {
                        id: "memory-content".into(),
                        hash: h,
                    },
                    evidence_ref: "evidence".into(),
                    pinned: false,
                    expires_ms: None,
                },
                106,
            )
            .await?;
        }
        db.close().await;
        let OfflineSnapshot::TestJobs { project, page } = review_existing(
            dir.path(),
            OfflineRequest::TestJobs {
                project: p.clone(),
                after: None,
            },
        )
        .await?
        else {
            return Err(StoreError::Integrity);
        };
        assert_eq!(project, p);
        assert_eq!(page.records.len(), 15);
        assert_eq!(page.records[0].state, TestJobState::Cancelled);
        assert!(page.records.iter().all(|r| !r.has_result));
        let next = page.next.ok_or(StoreError::Integrity)?;
        let OfflineSnapshot::TestJobs { page, .. } = review_existing(
            dir.path(),
            OfflineRequest::TestJobs {
                project: p.clone(),
                after: Some(next),
            },
        )
        .await?
        else {
            return Err(StoreError::Integrity);
        };
        assert_eq!(page.records.len(), 2);
        assert!(page.next.is_none());
        let OfflineSnapshot::TestJobs { page, .. } = review_existing(
            dir.path(),
            OfflineRequest::TestJobs {
                project: other.clone(),
                after: None,
            },
        )
        .await?
        else {
            return Err(StoreError::Integrity);
        };
        assert!(page.records.is_empty());
        let OfflineSnapshot::ProjectMemory {
            consent: Some(c),
            records,
            next: Some(cursor),
            ..
        } = review_existing(
            dir.path(),
            OfflineRequest::ProjectMemory {
                project: p.clone(),
                consent: None,
                after: None,
            },
        )
        .await?
        else {
            return Err(StoreError::Integrity);
        };
        assert_eq!(c.revision, 1);
        assert!(c.enabled);
        assert_eq!(records.len(), 15);
        assert_eq!(cursor, "mem-14");
        assert!(!format!("{records:?}").contains("memory-content"));
        let OfflineSnapshot::ProjectMemory { records, next, .. } = review_existing(
            dir.path(),
            OfflineRequest::ProjectMemory {
                project: p.clone(),
                consent: Some(1),
                after: Some(cursor.clone()),
            },
        )
        .await?
        else {
            return Err(StoreError::Integrity);
        };
        assert_eq!(records.len(), 2);
        assert!(next.is_none());
        let OfflineSnapshot::ProjectMemory {
            consent: None,
            records,
            ..
        } = review_existing(
            dir.path(),
            OfflineRequest::ProjectMemory {
                project: other,
                consent: None,
                after: None,
            },
        )
        .await?
        else {
            return Err(StoreError::Integrity);
        };
        assert!(records.is_empty());
        let mut db = Instance::open(dir.path()).await?;
        db.set_project_memory_consent(uid, &p, 1, false, "actor", 107)
            .await?;
        db.close().await;
        assert!(matches!(
            review_existing(
                dir.path(),
                OfflineRequest::ProjectMemory {
                    project: p.clone(),
                    consent: Some(1),
                    after: Some(cursor)
                }
            )
            .await,
            Err(StoreError::SourceChanged)
        ));
        let OfflineSnapshot::ProjectMemory {
            consent: Some(c),
            records,
            next,
            ..
        } = review_existing(
            dir.path(),
            OfflineRequest::ProjectMemory {
                project: p,
                consent: None,
                after: None,
            },
        )
        .await?
        else {
            return Err(StoreError::Integrity);
        };
        assert!(!c.enabled);
        assert!(records.is_empty());
        assert!(next.is_none());
        Ok(())
    }
    #[tokio::test]
    async fn extensions_review_preserves_scope_and_cursor() -> Result<()> {
        use crate::{ExtensionDraft, ExtensionKind};
        let dir = private()?;
        let mut db = Instance::initialize(dir.path()).await?;
        let uid = local_uid()?;
        let owner = OwnerId::parse("owner").map_err(|_| StoreError::Integrity)?;
        let w = workspace()?;
        db.bind_local_owner(uid, &owner).await?;
        db.create_workspace(uid, &w).await?;
        let global = PreferenceScope::Global;
        let local = PreferenceScope::Workspace(w);
        for i in 0..17 {
            db.record_extension(
                uid,
                &global,
                &ExtensionDraft {
                    id: format!("ext-{i:02}"),
                    kind: ExtensionKind::Skill,
                    origin_ref: "private-origin".into(),
                },
                1,
            )
            .await?;
        }
        db.record_extension(
            uid,
            &local,
            &ExtensionDraft {
                id: "local".into(),
                kind: ExtensionKind::Mcp,
                origin_ref: "private-origin".into(),
            },
            1,
        )
        .await?;
        db.close().await;
        let OfflineSnapshot::Extensions { page, scope } = review_existing(
            dir.path(),
            OfflineRequest::Extensions {
                scope: global.clone(),
                after: None,
            },
        )
        .await?
        else {
            return Err(StoreError::Integrity);
        };
        assert_eq!(scope, global);
        assert_eq!(page.records.len(), 15);
        assert!(page.records.iter().all(|r| r.active_revision.is_none()));
        let cursor = page.next.ok_or(StoreError::Integrity)?;
        assert_eq!(cursor, "ext-14");
        let OfflineSnapshot::Extensions { page, .. } = review_existing(
            dir.path(),
            OfflineRequest::Extensions {
                scope: global,
                after: Some(cursor),
            },
        )
        .await?
        else {
            return Err(StoreError::Integrity);
        };
        assert_eq!(page.records.len(), 2);
        assert!(page.next.is_none());
        let OfflineSnapshot::Extensions { page, scope } = review_existing(
            dir.path(),
            OfflineRequest::Extensions {
                scope: local.clone(),
                after: None,
            },
        )
        .await?
        else {
            return Err(StoreError::Integrity);
        };
        assert_eq!(scope, local);
        assert_eq!(page.records.len(), 1);
        assert_eq!(page.records[0].id, "local");
        let missing = WorkspaceId::parse("missing").map_err(|_| StoreError::Integrity)?;
        assert!(
            review_existing(
                dir.path(),
                OfflineRequest::Extensions {
                    scope: PreferenceScope::Workspace(missing),
                    after: None
                }
            )
            .await
            .is_err()
        );
        Ok(())
    }
    #[tokio::test]
    async fn project_conversation_page_excludes_unbound_foreign_and_deleted() -> Result<()> {
        let dir = private()?;
        let mut db = Instance::initialize(dir.path()).await?;
        let uid = local_uid()?;
        let owner = OwnerId::parse("owner").map_err(|_| StoreError::Integrity)?;
        let w = workspace()?;
        let p = ProjectId::parse("p").map_err(|_| StoreError::Integrity)?;
        let other = ProjectId::parse("other").map_err(|_| StoreError::Integrity)?;
        let retired = ProjectId::parse("retired").map_err(|_| StoreError::Integrity)?;
        db.bind_local_owner(uid, &owner).await?;
        db.create_workspace(uid, &w).await?;
        for project in [&p, &other, &retired] {
            db.create_project(uid, project, &w).await?;
        }
        db.retire_project(uid, &retired).await?;
        for i in 0..18 {
            let chat = ConversationId::parse(&format!("chat-{i:02}"))
                .map_err(|_| StoreError::Integrity)?;
            db.create_named_conversation(uid, &chat, &format!("Named chat {i}"), 1)
                .await?;
            db.bind_conversation_project(uid, &chat, &p).await?;
            if i == 17 {
                db.delete_conversation(uid, &chat, 2).await?;
            }
        }
        let other_chat = ConversationId::parse("other-chat").map_err(|_| StoreError::Integrity)?;
        let unbound = ConversationId::parse("unbound").map_err(|_| StoreError::Integrity)?;
        db.create_conversation(uid, &other_chat, 1).await?;
        db.bind_conversation_project(uid, &other_chat, &other)
            .await?;
        db.create_conversation(uid, &unbound, 1).await?;
        assert!(matches!(
            db.list_project_conversations(uid.wrapping_add(1), &p, None, 16)
                .await,
            Err(StoreError::CatalogUnavailable)
        ));
        assert!(matches!(
            db.list_project_conversations(uid, &p, None, 17).await,
            Err(StoreError::InvalidHistory)
        ));
        db.close().await;
        let OfflineSnapshot::ProjectConversations {
            project,
            workspace,
            records,
            titles,
            next: Some(cursor),
        } = review_existing(
            dir.path(),
            OfflineRequest::ProjectConversations {
                project: p.clone(),
                after: None,
            },
        )
        .await?
        else {
            return Err(StoreError::Integrity);
        };
        assert_eq!(project, p);
        assert_eq!(workspace, w);
        assert_eq!(records.len(), 15);
        assert_eq!(cursor.as_str(), "chat-14");
        assert_eq!(
            titles.get("chat-00").map(String::as_str),
            Some("Named chat 0")
        );
        let OfflineSnapshot::ProjectConversations { records, next, .. } = review_existing(
            dir.path(),
            OfflineRequest::ProjectConversations {
                project: p,
                after: Some(cursor),
            },
        )
        .await?
        else {
            return Err(StoreError::Integrity);
        };
        assert_eq!(
            records.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            vec!["chat-15", "chat-16"]
        );
        assert!(next.is_none());
        let OfflineSnapshot::ProjectConversations { records, .. } = review_existing(
            dir.path(),
            OfflineRequest::ProjectConversations {
                project: other,
                after: None,
            },
        )
        .await?
        else {
            return Err(StoreError::Integrity);
        };
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].id, other_chat);
        assert!(matches!(
            review_existing(
                dir.path(),
                OfflineRequest::ProjectConversations {
                    project: retired,
                    after: None
                }
            )
            .await,
            Err(StoreError::CatalogUnavailable)
        ));
        Instance::open(dir.path()).await?.close().await;
        Ok(())
    }
    #[tokio::test]
    async fn provider_history_binds_exact_epoch_session_run_and_usage() -> Result<()> {
        use ai_domain::{CorrelationId, Origin, RunEvent, RunEventInput, RunId, RunState, Version};
        use providers::{AccountKey, Observation, Query, View};
        let dir = private()?;
        let mut db = Instance::initialize(dir.path()).await?;
        let uid = local_uid()?;
        let owner = OwnerId::parse("owner").map_err(|_| StoreError::Integrity)?;
        let c = ConversationId::parse("chat").map_err(|_| StoreError::Integrity)?;
        let s = SessionId::parse("session").map_err(|_| StoreError::Integrity)?;
        let run = RunId::parse("run").map_err(|_| StoreError::Integrity)?;
        db.bind_local_owner(uid, &owner).await?;
        db.create_conversation(uid, &c, 1).await?;
        db.create_session(uid, &s, 2).await?;
        let event = RunEvent::new(RunEventInput {
            owner: owner.clone(),
            run: run.clone(),
            correlation: CorrelationId::parse("corr").map_err(|_| StoreError::Integrity)?,
            created_ms: 3,
            timestamp_ms: 4,
            sequence: 1,
            version: Version::V1,
            origin: Origin::Local,
            state: RunState::Queued,
        })
        .map_err(|_| StoreError::Integrity)?;
        db.append_session_start(uid, &s, &event).await?;
        sqlx::query("INSERT INTO provider_account_epoch(owner_id,account_id,epoch,provider,billing_kind,credential_ref,bound_ms) VALUES('owner','a',1,'codex','subscription','private-vault-ref',2)").execute(&db.pool).await?;
        sqlx::query(
            "INSERT INTO provider_capability_revision VALUES('owner','a',1,1,'adapter',?,3,100)",
        )
        .bind(vec![1u8; 32])
        .execute(&db.pool)
        .await?;
        sqlx::query("INSERT INTO provider_session_binding VALUES('owner','session','a',1,'private-thread',1,4)").execute(&db.pool).await?;
        sqlx::query(
            "INSERT INTO provider_turn_binding VALUES('owner','run','session','private-turn',5)",
        )
        .execute(&db.pool)
        .await?;
        for i in 1..=17_i64 {
            let (value, observation) = if i == 17 {
                (None, "unknown")
            } else {
                (Some(i), "measured")
            };
            sqlx::query("INSERT INTO provider_usage_receipt VALUES('owner','run',?,'input_tokens',?,?,'private-evidence',?)")
                .bind(i).bind(value).bind(observation).bind(5+i).execute(&db.pool).await?;
        }
        sqlx::query(
            "UPDATE provider_account_epoch SET revoked_ms=30 WHERE account_id='a' AND epoch=1",
        )
        .execute(&db.pool)
        .await?;
        sqlx::query("INSERT INTO provider_account_epoch(owner_id,account_id,epoch,provider,billing_kind,credential_ref,bound_ms) VALUES('owner','a',2,'codex','subscription','different-vault-ref',31)").execute(&db.pool).await?;
        db.close().await;
        let old = AccountKey {
            id: "a".into(),
            epoch: 1,
        };
        let new = AccountKey {
            id: "a".into(),
            epoch: 2,
        };
        let OfflineSnapshot::Providers {
            view: View::Accounts { rows, .. },
        } = review_existing(
            dir.path(),
            OfflineRequest::Providers {
                query: Query::Accounts {
                    unrevoked_only: false,
                    after: None,
                },
            },
        )
        .await?
        else {
            return Err(StoreError::Integrity);
        };
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].revoked_ms, Some(30));
        assert_eq!(rows[1].key, new);
        assert!(!format!("{rows:?}").contains("private-vault-ref"));
        let OfflineSnapshot::Providers {
            view: View::Accounts { rows, .. },
        } = review_existing(
            dir.path(),
            OfflineRequest::Providers {
                query: Query::Accounts {
                    unrevoked_only: true,
                    after: None,
                },
            },
        )
        .await?
        else {
            return Err(StoreError::Integrity);
        };
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].key, new);
        let OfflineSnapshot::Providers {
            view: View::Sessions { rows, .. },
        } = review_existing(
            dir.path(),
            OfflineRequest::Providers {
                query: Query::Sessions {
                    account: old.clone(),
                    after: None,
                },
            },
        )
        .await?
        else {
            return Err(StoreError::Integrity);
        };
        assert_eq!(rows[0].id, s);
        assert_eq!(
            rows[0].recovery_state,
            crate::ProviderSessionState::AccountRevoked
        );
        assert!(rows[0].observed_ms >= 30);
        assert!(!format!("{rows:?}").contains("private-thread"));
        assert!(matches!(
            review_existing(
                dir.path(),
                OfflineRequest::Providers {
                    query: Query::Runs {
                        account: new.clone(),
                        session: s.clone(),
                        after: None
                    }
                }
            )
            .await,
            Err(StoreError::HistoryUnavailable)
        ));
        let OfflineSnapshot::Providers {
            view: View::Runs { rows, session, .. },
        } = review_existing(
            dir.path(),
            OfflineRequest::Providers {
                query: Query::Runs {
                    account: old.clone(),
                    session: s.clone(),
                    after: None,
                },
            },
        )
        .await?
        else {
            return Err(StoreError::Integrity);
        };
        assert_eq!(rows[0].id, run);
        assert_eq!(rows[0].receipts, 17);
        assert_eq!(
            session.recovery_state,
            crate::ProviderSessionState::AccountRevoked
        );
        let OfflineSnapshot::Providers {
            view:
                View::Usage {
                    rows,
                    next: Some(next),
                    ..
                },
        } = review_existing(
            dir.path(),
            OfflineRequest::Providers {
                query: Query::Usage {
                    account: old.clone(),
                    session: s.clone(),
                    run: run.clone(),
                    after: 0,
                },
            },
        )
        .await?
        else {
            return Err(StoreError::Integrity);
        };
        assert_eq!(rows.len(), 15);
        assert_eq!(next, 15);
        let OfflineSnapshot::Providers {
            view: View::Usage { rows, next, .. },
        } = review_existing(
            dir.path(),
            OfflineRequest::Providers {
                query: Query::Usage {
                    account: old,
                    session: s,
                    run,
                    after: next,
                },
            },
        )
        .await?
        else {
            return Err(StoreError::Integrity);
        };
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1].observation, Observation::Unknown);
        assert_eq!(rows[1].value, None);
        assert!(next.is_none());
        Instance::open(dir.path()).await?.close().await;
        Ok(())
    }
    #[tokio::test]
    async fn authority_history_is_conversation_bound_and_paginated() -> Result<()> {
        use ai_domain::{CorrelationId, Origin, RunEvent, RunEventInput, RunId, RunState, Version};
        use authority::{CallState, Query, QuestionState, View};
        let dir = private()?;
        let mut db = Instance::initialize(dir.path()).await?;
        let uid = local_uid()?;
        let owner = OwnerId::parse("owner").map_err(|_| StoreError::Integrity)?;
        let c = ConversationId::parse("chat").map_err(|_| StoreError::Integrity)?;
        let other = ConversationId::parse("other").map_err(|_| StoreError::Integrity)?;
        db.bind_local_owner(uid, &owner).await?;
        for (chat, s, r) in [(&c, "s", "r"), (&other, "s2", "r2")] {
            let session = SessionId::parse(s).map_err(|_| StoreError::Integrity)?;
            db.create_conversation(uid, chat, 1).await?;
            db.create_session(uid, &session, 2).await?;
            let event = RunEvent::new(RunEventInput {
                owner: owner.clone(),
                run: RunId::parse(r).map_err(|_| StoreError::Integrity)?,
                correlation: CorrelationId::parse("corr").map_err(|_| StoreError::Integrity)?,
                created_ms: 3,
                timestamp_ms: 4,
                sequence: 1,
                version: Version::V1,
                origin: Origin::Local,
                state: RunState::Queued,
            })
            .map_err(|_| StoreError::Integrity)?;
            db.append_session_start(uid, &session, &event).await?;
        }
        sqlx::query("INSERT INTO cas_blob(hash,bytes,committed_ms) VALUES(?,10,5)")
            .bind(vec![1u8; 32])
            .execute(&db.pool)
            .await?;
        for (session, run) in [("s", "r"), ("s2", "r2")] {
            sqlx::query("INSERT INTO cas_ref(owner_id,scope_kind,scope_id,namespace,object_id,blob_hash,created_ms) VALUES('owner',3,?,'artifact','spec',?,5)")
                .bind(session).bind(vec![1u8;32]).execute(&db.pool).await?;
            for i in 0..if session == "s" { 17 } else { 1 } {
                let q = format!("{session}-q-{i:02}");
                let call = format!("{session}-call-{i:02}");
                sqlx::query("INSERT INTO question_request(owner_id,question_id,run_id,session_id,spec_ref,spec_hash,created_ms,expires_ms,updated_ms) VALUES('owner',?,?,?,'spec',?,6,100,6)")
                    .bind(&q).bind(run).bind(session).bind(vec![1u8;32]).execute(&db.pool).await?;
                sqlx::query("INSERT INTO tool_call_intent(owner_id,call_id,run_id,session_id,idempotency_key,tool_id,action,schema_hash,args_hash,target_hash,effective_policy_hash,created_ms,deadline_ms) VALUES('owner',?,?,?,?, 'tool','read',?,?,?, ?,6,100)")
                    .bind(&call).bind(run).bind(session).bind(&call).bind(vec![2u8;32]).bind(vec![3u8;32]).bind(vec![4u8;32]).bind(vec![5u8;32]).execute(&db.pool).await?;
            }
        }
        sqlx::query("INSERT INTO question_blocker VALUES('owner','s-q-00','task')")
            .execute(&db.pool)
            .await?;
        sqlx::query("INSERT INTO question_answer(owner_id,question_id,session_id,version,idempotency_key,answer_ref,answer_hash,answered_ms,complete) VALUES('owner','s-q-00','s',1,'answer-1','spec',?,7,1)")
            .bind(vec![1u8;32]).execute(&db.pool).await?;
        sqlx::query("INSERT INTO tool_approval VALUES('owner','approval','s-call-00','operator','approved',7,90)").execute(&db.pool).await?;
        sqlx::query("INSERT INTO tool_call_event(owner_id,call_id,seq,state,recorded_ms,approval_id) VALUES('owner','s-call-00',1,'dispatch_intent',8,'approval')").execute(&db.pool).await?;
        sqlx::query("INSERT INTO tool_call_event(owner_id,call_id,seq,state,recorded_ms) VALUES('owner','s-call-00',2,'unknown',9)").execute(&db.pool).await?;
        db.close().await;
        let OfflineSnapshot::Authority {
            view:
                View::Questions {
                    rows,
                    next: Some(next),
                    ..
                },
            ..
        } = review_existing(
            dir.path(),
            OfflineRequest::Authority {
                chat: c.clone(),
                query: Query::Questions {
                    pending_only: false,
                    after: None,
                },
            },
        )
        .await?
        else {
            return Err(StoreError::Integrity);
        };
        assert_eq!(rows.len(), 15);
        assert_eq!(next, "s-q-14");
        assert_eq!(rows[0].state, QuestionState::Answered);
        assert_eq!(rows[0].blockers, 1);
        let OfflineSnapshot::Authority {
            view: View::Questions { rows, next, .. },
            ..
        } = review_existing(
            dir.path(),
            OfflineRequest::Authority {
                chat: c.clone(),
                query: Query::Questions {
                    pending_only: false,
                    after: Some(next),
                },
            },
        )
        .await?
        else {
            return Err(StoreError::Integrity);
        };
        assert_eq!(rows.len(), 2);
        assert!(next.is_none());
        let OfflineSnapshot::Authority {
            view: View::Questions { rows, .. },
            ..
        } = review_existing(
            dir.path(),
            OfflineRequest::Authority {
                chat: c.clone(),
                query: Query::Questions {
                    pending_only: true,
                    after: None,
                },
            },
        )
        .await?
        else {
            return Err(StoreError::Integrity);
        };
        assert_eq!(rows[0].id, "s-q-01");
        let OfflineSnapshot::Authority {
            view: View::Answers { question, rows, .. },
            ..
        } = review_existing(
            dir.path(),
            OfflineRequest::Authority {
                chat: c.clone(),
                query: Query::Answers {
                    question: "s-q-00".into(),
                    after: 0,
                },
            },
        )
        .await?
        else {
            return Err(StoreError::Integrity);
        };
        assert!(question.complete);
        assert_eq!(rows.len(), 1);
        assert!(rows[0].complete);
        let OfflineSnapshot::Authority {
            view: View::Events { call, rows, .. },
            ..
        } = review_existing(
            dir.path(),
            OfflineRequest::Authority {
                chat: c.clone(),
                query: Query::Events {
                    call: "s-call-00".into(),
                    after: 0,
                },
            },
        )
        .await?
        else {
            return Err(StoreError::Integrity);
        };
        assert_eq!(call.state, CallState::Unknown);
        assert_eq!(rows.len(), 2);
        assert!(rows[0].approval_recorded);
        assert!(!rows[1].evidence_recorded);
        assert!(matches!(
            review_existing(
                dir.path(),
                OfflineRequest::Authority {
                    chat: other.clone(),
                    query: Query::Answers {
                        question: "s-q-00".into(),
                        after: 0
                    }
                }
            )
            .await,
            Err(StoreError::HistoryUnavailable)
        ));
        assert!(matches!(
            review_existing(
                dir.path(),
                OfflineRequest::Authority {
                    chat: other,
                    query: Query::Events {
                        call: "s-call-00".into(),
                        after: 0
                    }
                }
            )
            .await,
            Err(StoreError::HistoryUnavailable)
        ));
        Instance::open(dir.path()).await?.close().await;
        Ok(())
    }
    #[tokio::test]
    async fn standalone_cache_reader_preserves_bytes_and_checks_owner() -> Result<()> {
        use crate::marketplace_cache::{Cache, Kind, payload_digest};
        use sqlx::{
            Connection, SqliteConnection,
            sqlite::{SqliteConnectOptions, SqliteJournalMode},
        };
        let dir = private()?;
        let path = dir.path().join("marketplace.sqlite");
        assert!(matches!(
            review_marketplace_cache(&path, [1; 32], Kind::Models).await,
            Err(StoreError::MissingDatabase)
        ));
        let opts = SqliteConnectOptions::new()
            .filename(&path)
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Delete);
        let mut cache = Cache::create(SqliteConnection::connect_with(&opts).await?, [1; 32])
            .await
            .map_err(|_| StoreError::Integrity)?;
        let bytes = b"fixture";
        let hash = payload_digest(bytes);
        cache
            .put([1; 32], Kind::Models, 0, bytes, hash, 1, 100)
            .await
            .map_err(|_| StoreError::Integrity)?;
        cache.close().await.map_err(|_| StoreError::Integrity)?;
        let before = fs::read(&path)?;
        let got = review_marketplace_cache(&path, [1; 32], Kind::Models)
            .await?
            .ok_or(StoreError::Integrity)?;
        assert_eq!(got.bytes, bytes);
        assert_eq!(got.generation, 1);
        assert!(matches!(
            review_marketplace_cache(&path, [2; 32], Kind::Models).await,
            Err(StoreError::OwnerBinding)
        ));
        assert!(
            review_marketplace_cache(&path, [1; 32], Kind::Connectors)
                .await?
                .is_none()
        );
        assert_eq!(fs::read(&path)?, before);
        fs::write(dir.path().join("marketplace.sqlite-journal"), b"")?;
        assert!(matches!(
            review_marketplace_cache(&path, [1; 32], Kind::Models).await,
            Err(StoreError::UnsafePath)
        ));
        Ok(())
    }
    #[tokio::test]
    async fn missing_does_not_create_lock_or_database() -> Result<()> {
        let dir = private()?;
        assert!(matches!(
            review_existing(
                dir.path(),
                OfflineRequest::Library {
                    workspace: workspace()?
                }
            )
            .await,
            Err(StoreError::MissingDatabase)
        ));
        assert!(fs::read_dir(dir.path())?.next().is_none());
        Ok(())
    }
    #[tokio::test]
    async fn active_writer_and_unbound_owner_are_distinct() -> Result<()> {
        let dir = private()?;
        let db = Instance::initialize(dir.path()).await?;
        assert!(matches!(
            review_existing(
                dir.path(),
                OfflineRequest::Library {
                    workspace: workspace()?
                }
            )
            .await,
            Err(StoreError::Busy)
        ));
        db.close().await;
        assert!(matches!(
            review_existing(
                dir.path(),
                OfflineRequest::Library {
                    workspace: workspace()?
                }
            )
            .await,
            Err(StoreError::OwnerBinding)
        ));
        Ok(())
    }
    #[cfg(feature = "tool-scope")]
    #[tokio::test]
    async fn conversation_review_resolves_project_and_rejects_retirement() -> Result<()> {
        let dir = private()?;
        let mut db = Instance::initialize(dir.path()).await?;
        let uid = local_uid()?;
        let owner = OwnerId::parse("owner").map_err(|_| StoreError::Integrity)?;
        let w = workspace()?;
        let p = ProjectId::parse("p").map_err(|_| StoreError::Integrity)?;
        let c = ConversationId::parse("chat").map_err(|_| StoreError::Integrity)?;
        db.bind_local_owner(uid, &owner).await?;
        db.create_workspace(uid, &w).await?;
        db.create_project(uid, &p, &w).await?;
        db.create_conversation(uid, &c, 1).await?;
        db.bind_conversation_project(uid, &c, &p).await?;
        db.close().await;
        let view = OfflineProjectReview::open_conversation(dir.path(), &c).await?;
        assert_eq!(view.scope().owner, owner);
        assert_eq!(view.scope().project.as_ref(), Some(&p));
        assert_eq!(view.scope().conversation.as_ref(), Some(&c));
        assert!(matches!(
            Instance::open(dir.path()).await,
            Err(StoreError::Busy)
        ));
        view.finish().await?;
        let mut db = Instance::open(dir.path()).await?;
        db.retire_project(uid, &p).await?;
        db.close().await;
        assert!(matches!(
            OfflineProjectReview::open_conversation(dir.path(), &c).await,
            Err(StoreError::CatalogUnavailable)
        ));
        Ok(())
    }
    #[cfg(feature = "tool-scope")]
    #[tokio::test]
    async fn project_review_holds_existing_lease_and_rejects_unknown_scope() -> Result<()> {
        let dir = private()?;
        let project = ProjectId::parse("p").map_err(|_| StoreError::Integrity)?;
        assert!(matches!(
            OfflineProjectReview::open(dir.path(), &project).await,
            Err(StoreError::MissingDatabase)
        ));
        assert!(fs::read_dir(dir.path())?.next().is_none());
        let mut db = Instance::initialize(dir.path()).await?;
        let uid = local_uid()?;
        let owner = OwnerId::parse("owner").map_err(|_| StoreError::Integrity)?;
        let w = workspace()?;
        db.bind_local_owner(uid, &owner).await?;
        db.create_workspace(uid, &w).await?;
        db.create_project(uid, &project, &w).await?;
        db.close().await;
        let unknown = ProjectId::parse("missing").map_err(|_| StoreError::Integrity)?;
        assert!(matches!(
            OfflineProjectReview::open(dir.path(), &unknown).await,
            Err(StoreError::CatalogUnavailable)
        ));
        let review = OfflineProjectReview::open(dir.path(), &project).await?;
        assert_eq!(review.scope().owner, owner);
        assert_eq!(review.scope().workspace, w);
        assert_eq!(review.scope().project.as_ref(), Some(&project));
        assert!(review.scope().conversation.is_none());
        assert!(matches!(
            Instance::open(dir.path()).await,
            Err(StoreError::Busy)
        ));
        review.finish().await?;
        Instance::open(dir.path()).await?.close().await;
        Ok(())
    }
    #[tokio::test]
    async fn conversation_catalog_and_message_cursor_are_bounded() -> Result<()> {
        let dir = private()?;
        let mut db = Instance::initialize(dir.path()).await?;
        let uid = local_uid()?;
        let owner = OwnerId::parse("owner").map_err(|_| StoreError::Integrity)?;
        db.bind_local_owner(uid, &owner).await?;
        for i in 0..17 {
            let chat = ConversationId::parse(&format!("chat-{i:02}"))
                .map_err(|_| StoreError::Integrity)?;
            db.create_conversation(uid, &chat, 1).await?;
        }
        let chat = ConversationId::parse("chat-00").map_err(|_| StoreError::Integrity)?;
        for i in 0..5 {
            let id =
                MessageId::parse(&format!("message-{i}")).map_err(|_| StoreError::Integrity)?;
            db.append_message(uid, &chat, &id, MessageRole::User, "body", 2)
                .await?;
        }
        db.close().await;
        let OfflineSnapshot::Conversations {
            records,
            next: Some(cursor),
            ..
        } = review_existing(dir.path(), OfflineRequest::Conversations { after: None }).await?
        else {
            return Err(StoreError::Integrity);
        };
        assert_eq!(records.len(), 15);
        assert_eq!(cursor.as_str(), "chat-14");
        let OfflineSnapshot::Conversations { records, next, .. } = review_existing(
            dir.path(),
            OfflineRequest::Conversations {
                after: Some(cursor),
            },
        )
        .await?
        else {
            return Err(StoreError::Integrity);
        };
        assert_eq!(records.len(), 2);
        assert!(next.is_none());
        let OfflineSnapshot::Chat {
            messages,
            next: Some(cursor),
            ..
        } = review_existing(
            dir.path(),
            OfflineRequest::Chat {
                chat: chat.clone(),
                after: 0,
            },
        )
        .await?
        else {
            return Err(StoreError::Integrity);
        };
        assert_eq!(messages.len(), 4);
        assert_eq!(cursor, messages[3].sequence);
        let OfflineSnapshot::Chat { messages, next, .. } = review_existing(
            dir.path(),
            OfflineRequest::Chat {
                chat,
                after: cursor,
            },
        )
        .await?
        else {
            return Err(StoreError::Integrity);
        };
        assert_eq!(messages.len(), 1);
        assert!(next.is_none());
        Ok(())
    }
    #[tokio::test]
    async fn catalog_pages_and_project_preferences_use_owner_scope() -> Result<()> {
        let dir = private()?;
        let mut db = Instance::initialize(dir.path()).await?;
        let uid = local_uid()?;
        let owner = OwnerId::parse("owner").map_err(|_| StoreError::Integrity)?;
        db.bind_local_owner(uid, &owner).await?;
        let w = workspace()?;
        db.create_workspace(uid, &w).await?;
        for i in 0..16 {
            let other =
                WorkspaceId::parse(&format!("w-{i:02}")).map_err(|_| StoreError::Integrity)?;
            db.create_workspace(uid, &other).await?;
            let project =
                ProjectId::parse(&format!("p-{i:02}")).map_err(|_| StoreError::Integrity)?;
            db.create_project(uid, &project, &w).await?;
        }
        let p = ProjectId::parse("p-00").map_err(|_| StoreError::Integrity)?;
        db.set_owner_preference(
            uid,
            &PreferenceScope::Workspace(w.clone()),
            Setting::Theme(Theme::Dark),
        )
        .await?;
        db.close().await;
        let OfflineSnapshot::Workspaces {
            records,
            next: Some(cursor),
            ..
        } = review_existing(dir.path(), OfflineRequest::Workspaces { after: None }).await?
        else {
            return Err(StoreError::Integrity);
        };
        assert_eq!(records.len(), 15);
        let OfflineSnapshot::Workspaces { records, next, .. } = review_existing(
            dir.path(),
            OfflineRequest::Workspaces {
                after: Some(cursor),
            },
        )
        .await?
        else {
            return Err(StoreError::Integrity);
        };
        assert_eq!(records.len(), 2);
        assert!(next.is_none());
        let OfflineSnapshot::Projects {
            records,
            next: Some(cursor),
            ..
        } = review_existing(
            dir.path(),
            OfflineRequest::Projects {
                workspace: w.clone(),
                after: None,
            },
        )
        .await?
        else {
            return Err(StoreError::Integrity);
        };
        assert_eq!(records.len(), 15);
        let OfflineSnapshot::Projects { records, next, .. } = review_existing(
            dir.path(),
            OfflineRequest::Projects {
                workspace: w.clone(),
                after: Some(cursor),
            },
        )
        .await?
        else {
            return Err(StoreError::Integrity);
        };
        assert_eq!(records.len(), 1);
        assert!(next.is_none());
        let OfflineSnapshot::Preferences { theme, .. } = review_existing(
            dir.path(),
            OfflineRequest::Preferences {
                scope: PreferenceScope::Project(p),
            },
        )
        .await?
        else {
            return Err(StoreError::Integrity);
        };
        assert_eq!(theme.map(|r| r.source), Some(PreferenceScope::Workspace(w)));
        let missing = WorkspaceId::parse("missing").map_err(|_| StoreError::Integrity)?;
        assert!(matches!(
            review_existing(
                dir.path(),
                OfflineRequest::Projects {
                    workspace: missing,
                    after: None
                }
            )
            .await,
            Err(StoreError::CatalogUnavailable)
        ));
        Ok(())
    }
    #[tokio::test]
    async fn session_catalog_reports_closed_and_open_without_runtime_claim() -> Result<()> {
        let dir = private()?;
        let mut db = Instance::initialize(dir.path()).await?;
        let uid = local_uid()?;
        let owner = OwnerId::parse("owner").map_err(|_| StoreError::Integrity)?;
        let c = ConversationId::parse("chat").map_err(|_| StoreError::Integrity)?;
        db.bind_local_owner(uid, &owner).await?;
        db.create_conversation(uid, &c, 1).await?;
        for i in 0..17 {
            let session =
                SessionId::parse(&format!("session-{i:02}")).map_err(|_| StoreError::Integrity)?;
            db.create_session(uid, &session, &c, 2).await?;
            if i == 0 {
                db.close_session(uid, &session, 3).await?;
            }
        }
        db.close().await;
        let OfflineSnapshot::Sessions {
            records,
            next: Some(cursor),
            ..
        } = review_existing(dir.path(), OfflineRequest::Sessions { after: None }).await?
        else {
            return Err(StoreError::Integrity);
        };
        assert_eq!(records.len(), 15);
        assert_eq!(cursor.as_str(), "session-14");
        assert_eq!(records[0].closed_ms, Some(3));
        assert_eq!(records[1].closed_ms, None);
        assert!(records.iter().all(|r| r.conversation == c));
        let OfflineSnapshot::Sessions { records, next, .. } = review_existing(
            dir.path(),
            OfflineRequest::Sessions {
                after: Some(cursor),
            },
        )
        .await?
        else {
            return Err(StoreError::Integrity);
        };
        assert_eq!(records.len(), 2);
        assert!(next.is_none());
        Ok(())
    }
    #[tokio::test]
    async fn real_history_catalog_and_preferences() -> Result<()> {
        let dir = private()?;
        let mut db = Instance::initialize(dir.path()).await?;
        let uid = local_uid()?;
        let owner = OwnerId::parse("owner").map_err(|_| StoreError::Integrity)?;
        let w = workspace()?;
        let c = ConversationId::parse("chat").map_err(|_| StoreError::Integrity)?;
        let p = ProjectId::parse("p").map_err(|_| StoreError::Integrity)?;
        db.bind_local_owner(uid, &owner).await?;
        db.create_workspace(uid, &w).await?;
        db.create_project(uid, &p, &w).await?;
        db.create_conversation(uid, &c, 1).await?;
        let id = MessageId::parse("m").map_err(|_| StoreError::Integrity)?;
        db.append_message(uid, &c, &id, MessageRole::User, "actual\nmessage", 2)
            .await?;
        db.rename_conversation(uid, &c, "Conversation name").await?;
        db.rename_project(uid, &p, "Project name").await?;
        db.set_owner_preference(uid, &PreferenceScope::Global, Setting::Theme(Theme::Dark))
            .await?;
        db.close().await;
        let OfflineSnapshot::Chat {
            conversations,
            titles,
            messages,
            ..
        } = review_existing(dir.path(), OfflineRequest::Chat { chat: c, after: 0 }).await?
        else {
            return Err(StoreError::Integrity);
        };
        assert_eq!(conversations.len(), 1);
        assert_eq!(
            titles.get("chat").map(String::as_str),
            Some("Conversation name")
        );
        assert_eq!(conversations[0].title.as_deref(), Some("Conversation name"));
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].body, "actual\nmessage");
        let OfflineSnapshot::Library {
            projects, names, ..
        } = review_existing(
            dir.path(),
            OfflineRequest::Library {
                workspace: w.clone(),
            },
        )
        .await?
        else {
            return Err(StoreError::Integrity);
        };
        assert_eq!(projects[0].id, p);
        assert_eq!(names.get("p").map(String::as_str), Some("Project name"));
        assert_eq!(projects[0].display_name, "Project name");
        let OfflineSnapshot::Preferences {
            theme, language, ..
        } = review_existing(
            dir.path(),
            OfflineRequest::Preferences {
                scope: PreferenceScope::Workspace(w),
            },
        )
        .await?
        else {
            return Err(StoreError::Integrity);
        };
        assert_eq!(
            theme.map(|r| (r.value, r.source)),
            Some((Setting::Theme(Theme::Dark), PreferenceScope::Global))
        );
        assert!(language.is_none());
        let missing = ConversationId::parse("missing").map_err(|_| StoreError::Integrity)?;
        assert!(matches!(
            review_existing(
                dir.path(),
                OfflineRequest::Chat {
                    chat: missing,
                    after: 0
                }
            )
            .await,
            Err(StoreError::HistoryUnavailable)
        ));
        Instance::open(dir.path()).await?.close().await;
        Ok(())
    }
}
