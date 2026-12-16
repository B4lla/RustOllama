//! Explicit offline review of a trusted private instance.
//! No IPC, migrations or logical writes. SQLite may manage WAL/SHM sidecars.
use super::{
    DATABASE, SCHEMA, connect, lease_with_create, schema_version, validate_db_files,
    verify_schema,
};
use crate::{
    ConversationSummary, HistoryMessage, InstalledModelPage, Instance, MAX_MESSAGE_BYTES,
    PreferenceScope, ProjectRecord, ProviderAccountKey, ProviderAccountPage, ProviderKind,
    ProviderSessionState, ResolvedPreference, Result, SavedAttachmentPage, SettingKey, StoreError,
    WorkspaceRecord,
};
use ai_domain::{ConversationId, SessionId, WorkspaceId};
use std::path::Path;
#[cfg(target_os="linux")]
use super::local_uid;
#[derive(Clone)]
pub enum OfflineRequest {
    Chat { chat: ConversationId, after: u64 },
    Library { workspace: WorkspaceId },
    Preferences { scope: PreferenceScope },
    Providers,
}
/// Deliberately excludes opaque thread and vault references.
pub struct OfflineProviderSession {
    pub session: SessionId,
    pub account: ProviderAccountKey,
    pub provider: ProviderKind,
    pub state: ProviderSessionState,
    pub capability_revision: u64,
}
// No Debug: messages may contain private content.
pub enum OfflineSnapshot {
    Chat {
        chat: ConversationId,
        after: u64,
        conversations: Vec<ConversationSummary>,
        messages: Vec<HistoryMessage>,
    },
    Library {
        workspace: WorkspaceId,
        workspaces: Vec<WorkspaceRecord>,
        projects: Vec<ProjectRecord>,
        models: InstalledModelPage,
        attachments: SavedAttachmentPage,
    },
    Preferences {
        scope: PreferenceScope,
        theme: Option<ResolvedPreference>,
        language: Option<ResolvedPreference>,
    },
    Providers {
        accounts: ProviderAccountPage,
        sessions: Vec<OfflineProviderSession>,
        more_sessions: bool,
        observed_ms: u64,
    },
    #[cfg(all(windows,feature="credential-windows"))]
    WindowsProviders{accounts:ProviderAccountPage,selections:crate::ProviderSelectionPage,observed_ms:u64},
}
/// Kernel UID, existing exclusive cooperative lease, no caller-supplied UID
/// or writable Instance returned. This is not app authentication.
#[cfg(target_os="linux")]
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
                let messages=db.read_messages(uid,&chat,after,4).await?;
                if messages.iter().any(|m|m.body.is_empty()||m.body.len()>MAX_MESSAGE_BYTES||m.sequence<=after)
                    ||messages.windows(2).any(|p|p[0].sequence>=p[1].sequence){return Err(StoreError::Integrity);}
                Ok(OfflineSnapshot::Chat{chat,after,conversations,messages})
            }
            OfflineRequest::Library{workspace}=>{
                let workspaces=db.list_workspaces(uid,None,16).await?;
                let exists:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM local_owner l JOIN owner_workspace w ON w.owner_id=l.owner_id WHERE l.singleton=1 AND l.linux_uid=?1 AND w.workspace_id=?2)")
                    .bind(i64::from(uid)).bind(workspace.as_str()).fetch_one(&db.pool).await?;
                if exists!=1{return Err(StoreError::CatalogUnavailable);}
                let projects=db.list_projects(uid,&workspace,None,16).await?;
                if projects.iter().any(|p|p.workspace!=workspace){return Err(StoreError::Integrity);}
                let models=db.list_installed_model_references(uid,None,16).await?;
                let attachments=db.list_saved_attachment_references(uid,&PreferenceScope::Workspace(workspace.clone()),None,16).await?;
                Ok(OfflineSnapshot::Library{workspace,workspaces,projects,models,attachments})
            }
            OfflineRequest::Providers=>{
                let observed_ms=u64::try_from(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
                    .map_err(|_|StoreError::Integrity)?.as_millis()).map_err(|_|StoreError::IntegerRange)?;
                let accounts=db.list_provider_accounts(uid,None,16).await?;
                let page=db.list_saved_provider_sessions(uid,None,16,observed_ms).await?;
                let more_sessions=page.next.is_some();
                let sessions=page.records.into_iter().map(|r|OfflineProviderSession{
                    session:r.session,account:r.binding.account,provider:r.provider,state:r.state,
                    capability_revision:r.binding.capability_revision
                }).collect();
                Ok(OfflineSnapshot::Providers{accounts,sessions,more_sessions,observed_ms})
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
/// Read-only Windows metadata path; exclusive existing product lease.
#[cfg(all(windows,feature="credential-windows"))]
pub async fn review_existing(dir:&Path,request:OfflineRequest)->Result<OfflineSnapshot>{
    use ai_provider_gateway::claude::manual::native::catalog::windows::{principal::Principal,verify_product_store};
    if !matches!(request,OfflineRequest::Providers)||!dir.is_absolute(){return Err(StoreError::UnsafePath);}
    let principal=Principal::current().map_err(|_|StoreError::OwnerBinding)?;
    // The ACL gate checks path shape and ancestors before canonicalization.
    let dir=ai_provider_gateway::claude::manual::native::catalog::windows::canonical_product_store(&principal,dir).map_err(|_|StoreError::UnsafePath)?;
    let lease=lease_with_create(&dir,false)?;
    if !validate_db_files(&dir)?{return Err(StoreError::MissingDatabase);}
    verify_product_store(&principal,&dir).map_err(|_|StoreError::UnsafePath)?;
    let pool=connect(&dir.join(DATABASE),true).await?;
    let db=Instance{pool,_lease:lease,directory:dir.clone()};
    let result=async{
        let version=schema_version(&db.pool).await?;
        if version!=SCHEMA{return Err(StoreError::UnsupportedSchema(version));}
        verify_schema(&db.pool).await?;
        if db.windows_owner_id().await?.as_ref()!=Some(principal.owner()){return Err(StoreError::OwnerBinding);}
        let observed_ms=u64::try_from(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
            .map_err(|_|StoreError::Integrity)?.as_millis()).map_err(|_|StoreError::IntegerRange)?;
        let accounts=db.list_windows_native_accounts(None,16).await?;
        let selections=db.windows_provider_selections(None,16,observed_ms).await?;
        verify_product_store(&principal,&dir).map_err(|_|StoreError::UnsafePath)?;
        Ok(OfflineSnapshot::WindowsProviders{accounts,selections,observed_ms})
    }.await;
    db.close().await;
    result
}
#[cfg(all(test,target_os="linux"))]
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
    #[tokio::test]
    async fn saved_provider_accounts_and_revocations_are_observed_without_rebinding() -> Result<()>
    {
        use crate::{BillingKind, CapabilityDraft, ProviderAccountDraft};
        let dir = private()?;
        let mut db = Instance::initialize(dir.path()).await?;
        let uid = local_uid()?;
        let owner = OwnerId::parse("owner").map_err(|_| StoreError::Integrity)?;
        let c = ConversationId::parse("chat").map_err(|_| StoreError::Integrity)?;
        let session = SessionId::parse("s").map_err(|_| StoreError::Integrity)?;
        db.bind_local_owner(uid, &owner).await?;
        db.create_conversation(uid, &c, 100).await?;
        db.create_session(uid, &session, &c, 101).await?;
        let key = db
            .record_provider_account(
                uid,
                &ProviderAccountDraft {
                    id: "sub".into(),
                    provider: ProviderKind::Codex,
                    billing: BillingKind::Subscription,
                    vault_ref: Some("opaque-vault".into()),
                },
                0,
                105,
            )
            .await?;
        db.append_provider_capability(
            uid,
            &key,
            0,
            &CapabilityDraft {
                adapter_version: "adapter".into(),
                hash: [7; 32],
                expires_ms: None,
            },
            106,
        )
        .await?;
        db.bind_provider_session(uid, &session, &key, 1, "opaque-thread", 107)
            .await?;
        db.revoke_provider_account(uid, &key, 108).await?;
        db.close().await;
        let OfflineSnapshot::Providers {
            accounts,
            sessions,
            more_sessions,
            ..
        } = review_existing(dir.path(), OfflineRequest::Providers).await?
        else {
            return Err(StoreError::Integrity);
        };
        assert_eq!(accounts.records.len(), 1);
        assert_eq!(accounts.records[0].revoked_ms, Some(108));
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].account, key);
        assert_eq!(sessions[0].state, ProviderSessionState::AccountRevoked);
        assert!(!more_sessions);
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
        db.rename_project(uid, &p, "Real project").await?;
        db.create_named_conversation(uid, &c, "Real chat", 1)
            .await?;
        let id = MessageId::parse("m").map_err(|_| StoreError::Integrity)?;
        db.append_message(uid, &c, &id, MessageRole::User, "actual\nmessage", 2)
            .await?;
        db.set_owner_preference(uid, &PreferenceScope::Global, Setting::Theme(Theme::Dark))
            .await?;
        db.close().await;
        let OfflineSnapshot::Chat {
            conversations,
            messages,
            ..
        } = review_existing(dir.path(), OfflineRequest::Chat { chat: c, after: 0 }).await?
        else {
            return Err(StoreError::Integrity);
        };
        assert_eq!(conversations.len(), 1);
        assert_eq!(conversations[0].title.as_deref(), Some("Real chat"));
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].body, "actual\nmessage");
        let OfflineSnapshot::Library { projects, .. } = review_existing(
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
        assert_eq!(projects[0].display_name, "Real project");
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
