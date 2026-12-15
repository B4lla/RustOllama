//! Explicit offline review of a trusted private Linux instance.
//! No IPC, migrations or logical writes. SQLite may manage WAL/SHM sidecars.
use super::{DATABASE, SCHEMA, connect, lease_with_create, local_uid, schema_version, validate_db_files, verify_schema};
use crate::{ConversationSummary,HistoryMessage,Instance,PreferenceScope,ProjectRecord,ProjectRef,ResolvedPreference,
    Result,SettingKey,StoreError,WorkspaceRecord,MAX_MESSAGE_BYTES};
use ai_domain::{ConversationId,WorkspaceId,ProjectId};
use std::path::Path;
#[derive(Clone)]
pub enum OfflineRequest {
    Chat{chat:ConversationId,after:u64},
    Library{workspace:WorkspaceId},
    Preferences{scope:PreferenceScope},
    ConversationCatalog{after:Option<ConversationId>},
    WorkspaceCatalog{after:Option<WorkspaceId>},
    ProjectCatalog{workspace:WorkspaceId,after:Option<ProjectId>},
}
// No Debug: messages may contain private content.
pub enum OfflineSnapshot {
    Chat{chat:ConversationId,after:u64,conversations:Vec<ConversationSummary>,messages:Vec<HistoryMessage>,project:Option<ProjectRef>},
    Library{workspace:WorkspaceId,workspaces:Vec<WorkspaceRecord>,projects:Vec<ProjectRecord>},
    Preferences{scope:PreferenceScope,theme:Option<ResolvedPreference>,language:Option<ResolvedPreference>},
    ConversationCatalog{after:Option<ConversationId>,records:Vec<ConversationSummary>},
    WorkspaceCatalog{after:Option<WorkspaceId>,records:Vec<WorkspaceRecord>},
    ProjectCatalog{workspace:WorkspaceId,after:Option<ProjectId>,records:Vec<ProjectRecord>},
}
/// Kernel UID, existing exclusive cooperative lease, no caller-supplied UID
/// or writable Instance returned. This is not app authentication.
pub async fn review_existing(dir:&Path,request:OfflineRequest)->Result<OfflineSnapshot>{
    if !dir.is_absolute(){return Err(StoreError::UnsafePath);}
    let lease=lease_with_create(dir,false)?;
    if !validate_db_files(dir)?{return Err(StoreError::MissingDatabase);}
    let uid=local_uid()?;
    let pool=connect(&dir.join(DATABASE),true).await?;
    let db=Instance{pool,_lease:lease,directory:dir.to_owned()};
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
                let project=db.conversation_project(uid,&chat).await?;
                Ok(OfflineSnapshot::Chat{chat,after,conversations,messages,project})
            }
            OfflineRequest::Library{workspace}=>{
                let workspaces=db.list_workspaces(uid,None,16).await?;
                let exists:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM local_owner l JOIN owner_workspace w ON w.owner_id=l.owner_id WHERE l.singleton=1 AND l.linux_uid=?1 AND w.workspace_id=?2)")
                    .bind(i64::from(uid)).bind(workspace.as_str()).fetch_one(&db.pool).await?;
                if exists!=1{return Err(StoreError::CatalogUnavailable);}
                let projects=db.list_projects(uid,&workspace,None,16).await?;
                if projects.iter().any(|p|p.workspace!=workspace){return Err(StoreError::Integrity);}
                Ok(OfflineSnapshot::Library{workspace,workspaces,projects})
            }
            OfflineRequest::ConversationCatalog{after}=>{
                let records=db.list_conversations(uid,after.as_ref(),16).await?;
                Ok(OfflineSnapshot::ConversationCatalog{after,records})
            }
            OfflineRequest::WorkspaceCatalog{after}=>{
                let records=db.list_workspaces(uid,after.as_ref(),16).await?;
                Ok(OfflineSnapshot::WorkspaceCatalog{after,records})
            }
            OfflineRequest::ProjectCatalog{workspace,after}=>{
                let exists:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM local_owner l JOIN owner_workspace w ON w.owner_id=l.owner_id WHERE l.singleton=1 AND l.linux_uid=?1 AND w.workspace_id=?2 AND w.retired=0)")
                    .bind(i64::from(uid)).bind(workspace.as_str()).fetch_one(&db.pool).await?;
                if exists!=1{return Err(StoreError::CatalogUnavailable);}
                let records=db.list_projects(uid,&workspace,after.as_ref(),16).await?;
                if records.iter().any(|p|p.workspace!=workspace){return Err(StoreError::Integrity);}
                Ok(OfflineSnapshot::ProjectCatalog{workspace,after,records})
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
#[cfg(test)]
mod tests{
    use super::*;
    use ai_domain::{OwnerId,MessageId};
    use crate::{MessageRole,Setting,Theme};
    use std::{fs,os::unix::fs::PermissionsExt};
    fn private()->Result<tempfile::TempDir>{
        let dir=tempfile::tempdir()?;
        fs::set_permissions(dir.path(),fs::Permissions::from_mode(0o700))?;Ok(dir)
    }
    fn workspace()->Result<WorkspaceId>{WorkspaceId::parse("w").map_err(|_|StoreError::Integrity)}
    #[tokio::test]
    async fn missing_does_not_create_lock_or_database()->Result<()>{
        let dir=private()?;
        assert!(matches!(review_existing(dir.path(),OfflineRequest::Library{workspace:workspace()?}).await,Err(StoreError::MissingDatabase)));
        assert!(fs::read_dir(dir.path())?.next().is_none());Ok(())
    }
    #[tokio::test]
    async fn active_writer_and_unbound_owner_are_distinct()->Result<()>{
        let dir=private()?;let db=Instance::initialize(dir.path()).await?;
        assert!(matches!(review_existing(dir.path(),OfflineRequest::Library{workspace:workspace()?}).await,Err(StoreError::Busy)));
        db.close().await;
        assert!(matches!(review_existing(dir.path(),OfflineRequest::Library{workspace:workspace()?}).await,Err(StoreError::OwnerBinding)));Ok(())
    }
    #[tokio::test]
    async fn independent_catalog_pages_and_workspace_scope()->Result<()>{
        let dir=private()?;let mut db=Instance::initialize(dir.path()).await?;
        let uid=local_uid()?;let owner=OwnerId::parse("owner").map_err(|_|StoreError::Integrity)?;
        let w=workspace()?;db.bind_local_owner(uid,&owner).await?;db.create_workspace(uid,&w).await?;
        for i in 0..17{
            let chat=ConversationId::parse(&format!("chat-{i:02}")).map_err(|_|StoreError::Integrity)?;
            db.create_conversation(uid,&chat,1).await?;
        }
        let p=ProjectId::parse("project").map_err(|_|StoreError::Integrity)?;
        db.create_project(uid,&p,&w).await?;db.close().await;
        let OfflineSnapshot::ConversationCatalog{records,..}=review_existing(dir.path(),OfflineRequest::ConversationCatalog{after:None}).await?
            else{return Err(StoreError::Integrity);};
        assert_eq!(records.len(),16);
        let cursor=records.last().ok_or(StoreError::Integrity)?.id.clone();
        let OfflineSnapshot::ConversationCatalog{records,..}=review_existing(dir.path(),OfflineRequest::ConversationCatalog{after:Some(cursor)}).await?
            else{return Err(StoreError::Integrity);};
        assert_eq!(records.len(),1);assert_eq!(records[0].id.as_str(),"chat-16");
        let OfflineSnapshot::WorkspaceCatalog{records,..}=review_existing(dir.path(),OfflineRequest::WorkspaceCatalog{after:None}).await?
            else{return Err(StoreError::Integrity);};
        assert_eq!(records.len(),1);
        let OfflineSnapshot::ProjectCatalog{records,..}=review_existing(dir.path(),OfflineRequest::ProjectCatalog{workspace:w,after:None}).await?
            else{return Err(StoreError::Integrity);};
        assert_eq!(records.len(),1);assert_eq!(records[0].id,p);
        let missing=WorkspaceId::parse("missing").map_err(|_|StoreError::Integrity)?;
        assert!(matches!(review_existing(dir.path(),OfflineRequest::ProjectCatalog{workspace:missing,after:None}).await,Err(StoreError::CatalogUnavailable)));
        Ok(())
    }
    #[tokio::test]
    async fn real_history_catalog_and_preferences()->Result<()>{
        let dir=private()?;let mut db=Instance::initialize(dir.path()).await?;
        let uid=local_uid()?;let owner=OwnerId::parse("owner").map_err(|_|StoreError::Integrity)?;
        let w=workspace()?;let c=ConversationId::parse("chat").map_err(|_|StoreError::Integrity)?;
        let p=ProjectId::parse("p").map_err(|_|StoreError::Integrity)?;
        db.bind_local_owner(uid,&owner).await?;
        db.create_workspace(uid,&w).await?;db.create_project(uid,&p,&w).await?;
        db.create_conversation(uid,&c,1).await?;
        db.bind_conversation_project(uid,&c,&p).await?;
        let id=MessageId::parse("m").map_err(|_|StoreError::Integrity)?;
        db.append_message(uid,&c,&id,MessageRole::User,"actual\nmessage",2).await?;
        db.set_owner_preference(uid,&PreferenceScope::Global,Setting::Theme(Theme::Dark)).await?;
        db.close().await;
        let OfflineSnapshot::Chat{conversations,messages,project,..}=review_existing(dir.path(),OfflineRequest::Chat{chat:c,after:0}).await?
            else{return Err(StoreError::Integrity);};
        assert_eq!(conversations.len(),1);assert_eq!(messages.len(),1);assert_eq!(messages[0].body,"actual\nmessage");
        assert_eq!(project,Some(ProjectRef{workspace:w.clone(),project:p.clone()}));
        let OfflineSnapshot::Library{projects,..}=review_existing(dir.path(),OfflineRequest::Library{workspace:w.clone()}).await?
            else{return Err(StoreError::Integrity);};
        assert_eq!(projects[0].id,p);
        let OfflineSnapshot::Preferences{theme,language,..}=review_existing(dir.path(),OfflineRequest::Preferences{scope:PreferenceScope::Workspace(w)}).await?
            else{return Err(StoreError::Integrity);};
        assert_eq!(theme.map(|r|(r.value,r.source)),Some((Setting::Theme(Theme::Dark),PreferenceScope::Global)));assert!(language.is_none());
        let missing=ConversationId::parse("missing").map_err(|_|StoreError::Integrity)?;
        assert!(matches!(review_existing(dir.path(),OfflineRequest::Chat{chat:missing,after:0}).await,Err(StoreError::HistoryUnavailable)));
        Instance::open(dir.path()).await?.close().await;Ok(())
    }
}
