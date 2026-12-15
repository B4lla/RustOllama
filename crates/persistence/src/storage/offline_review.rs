//! Explicit offline review of a trusted private Linux instance.
//! No IPC or migrations. Review is read-only; separately opted-in local lab mutations reuse owner-scoped operations.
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
    MappingScope{workspace:WorkspaceId,project:Option<ProjectId>,chat:Option<ConversationId>},
}
// No Debug: messages may contain private content.
pub enum OfflineSnapshot {
    Chat{chat:ConversationId,after:u64,conversations:Vec<ConversationSummary>,messages:Vec<HistoryMessage>,project:Option<ProjectRef>},
    Library{workspace:WorkspaceId,workspaces:Vec<WorkspaceRecord>,projects:Vec<ProjectRecord>},
    Preferences{scope:PreferenceScope,theme:Option<ResolvedPreference>,language:Option<ResolvedPreference>},
    ConversationCatalog{after:Option<ConversationId>,records:Vec<ConversationSummary>},
    WorkspaceCatalog{after:Option<WorkspaceId>,records:Vec<WorkspaceRecord>},
    ProjectCatalog{workspace:WorkspaceId,after:Option<ProjectId>,records:Vec<ProjectRecord>},
    MappingScope{workspace:WorkspaceId,project:Option<ProjectId>,chat:Option<ConversationId>},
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
            OfflineRequest::MappingScope{workspace,project,chat}=>{
                let exists:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM local_owner l JOIN owner_workspace w ON w.owner_id=l.owner_id WHERE l.singleton=1 AND l.linux_uid=?1 AND w.workspace_id=?2 AND w.retired=0)")
                    .bind(i64::from(uid)).bind(workspace.as_str()).fetch_one(&db.pool).await?;
                if exists!=1{return Err(StoreError::CatalogUnavailable);}
                if let Some(p)=&project{active_project(&db,uid,&workspace,p).await?;}
                if let Some(c)=&chat{
                    let Some(p)=&project else{return Err(StoreError::CatalogUnavailable);};
                    let exists:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM local_owner l JOIN conversation c ON c.owner_id=l.owner_id WHERE l.singleton=1 AND l.linux_uid=?1 AND c.conversation_id=?2 AND c.deleted_ms IS NULL)").bind(i64::from(uid)).bind(c.as_str()).fetch_one(&db.pool).await?;
                    if exists!=1{return Err(StoreError::HistoryUnavailable);}
                    if db.conversation_project(uid,c).await?!=Some(ProjectRef{workspace:workspace.clone(),project:p.clone()}){return Err(StoreError::CatalogUnavailable);}
                }
                Ok(OfflineSnapshot::MappingScope{workspace,project,chat})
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
/// Explicit, local-only lab operation; never accepts a UID, arbitrary SQL,
/// arbitrary SQL or a filesystem path from a model.
#[derive(Clone,PartialEq,Eq)]
pub enum OfflineMutation {
    CreateChat{chat:ConversationId},
    CreateWorkspace{workspace:WorkspaceId},
    CreateProject{workspace:WorkspaceId,project:ProjectId},
    BindProject{chat:ConversationId,project:ProjectId,workspace:WorkspaceId},
    AppendUserMessage{chat:ConversationId,message:ai_domain::MessageId,body:String},
    DeleteChat{chat:ConversationId},
    RetireWorkspace{workspace:WorkspaceId},
    RetireProject{workspace:WorkspaceId,project:ProjectId},
    SetPreference{scope:PreferenceScope,setting:crate::Setting},
    ClearPreference{scope:PreferenceScope,key:SettingKey},
}
async fn active_project(db:&Instance,uid:u32,workspace:&WorkspaceId,project:&ProjectId)->Result<()>{
    let exists:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM owner_project p JOIN local_owner l USING(owner_id) JOIN owner_workspace w ON w.owner_id=p.owner_id AND w.workspace_id=p.workspace_id WHERE l.singleton=1 AND l.linux_uid=?1 AND p.project_id=?2 AND p.workspace_id=?3 AND p.retired=0 AND w.retired=0)")
        .bind(i64::from(uid)).bind(project.as_str()).bind(workspace.as_str()).fetch_one(&db.pool).await?;
    if exists!=1{return Err(StoreError::CatalogUnavailable);}
    Ok(())
}
fn mutation_now()->Result<u64>{
    let now=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_err(|_|StoreError::IntegerRange)?;
    u64::try_from(now.as_millis()).map_err(|_|StoreError::IntegerRange)
}
/// Same trusted-private-directory and existing exclusive lease as review.
/// No implicit creation of instance/lock, schema migration or retry.
pub async fn mutate_existing(dir:&Path,operation:OfflineMutation)->Result<()>{
    if !dir.is_absolute(){return Err(StoreError::UnsafePath);}
    let lease=lease_with_create(dir,false)?;
    if !validate_db_files(dir)?{return Err(StoreError::MissingDatabase);}
    let uid=local_uid()?;
    let path=dir.join(DATABASE);
    let ro=connect(&path,true).await?;
    let checked=async{
        let version=schema_version(&ro).await?;
        if version!=SCHEMA{return Err(StoreError::UnsupportedSchema(version));}
        verify_schema(&ro).await?;
        let bound:Option<i64>=sqlx::query_scalar("SELECT linux_uid FROM local_owner WHERE singleton=1")
            .fetch_optional(&ro).await?;
        if bound!=Some(i64::from(uid)){return Err(StoreError::OwnerBinding);}
        Ok(())
    }.await;
    ro.close().await;checked?;
    let pool=connect(&path,false).await?;
    let mut db=Instance{pool,_lease:lease,directory:dir.to_owned()};
    let result=async{
        match operation{
            OfflineMutation::CreateChat{chat}=>{
                db.create_conversation(uid,&chat,mutation_now()?).await
            }
            OfflineMutation::CreateWorkspace{workspace}=>db.create_workspace(uid,&workspace).await,
            OfflineMutation::CreateProject{workspace,project}=>db.create_project(uid,&project,&workspace).await,
            OfflineMutation::BindProject{chat,project,workspace}=>{
                // Recheck the exact selected scope under the lease. The
                // existing binding statement also rejects retired/deleted
                // records, preexisting bindings and session-linked chats.
                active_project(&db,uid,&workspace,&project).await?;
                db.bind_conversation_project(uid,&chat,&project).await
            }
            OfflineMutation::AppendUserMessage{chat,message,body}=>{
                if body.trim().is_empty()||body.len()>MAX_MESSAGE_BYTES{return Err(StoreError::InvalidHistory);}
                db.append_message(uid,&chat,&message,crate::MessageRole::User,&body,mutation_now()?).await.map(|_|())
            }
            OfflineMutation::DeleteChat{chat}=>db.delete_conversation(uid,&chat,mutation_now()?).await,
            OfflineMutation::RetireWorkspace{workspace}=>db.retire_workspace(uid,&workspace).await,
            OfflineMutation::RetireProject{workspace,project}=>{
                active_project(&db,uid,&workspace,&project).await?;
                db.retire_project(uid,&project).await
            }
            OfflineMutation::SetPreference{scope,setting}=>db.set_owner_preference(uid,&scope,setting).await,
            OfflineMutation::ClearPreference{scope,key}=>db.clear_owner_preference(uid,&scope,key).await,
        }
    }.await;
    db.close().await;result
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
    async fn explicit_mutations_require_existing_bound_instance_and_exact_scope()->Result<()>{
        let dir=private()?;let w=workspace()?;
        let create=OfflineMutation::CreateWorkspace{workspace:w.clone()};
        assert!(matches!(mutate_existing(dir.path(),create.clone()).await,Err(StoreError::MissingDatabase)));
        let db=Instance::initialize(dir.path()).await?;
        assert!(matches!(mutate_existing(dir.path(),create.clone()).await,Err(StoreError::Busy)));
        db.close().await;
        assert!(matches!(mutate_existing(dir.path(),create.clone()).await,Err(StoreError::OwnerBinding)));
        let db=Instance::open(dir.path()).await?;
        let uid=local_uid()?;let owner=OwnerId::parse("owner").map_err(|_|StoreError::Integrity)?;
        db.bind_local_owner(uid,&owner).await?;db.close().await;
        mutate_existing(dir.path(),create.clone()).await?;
        assert!(mutate_existing(dir.path(),create).await.is_err());
        let p=ProjectId::parse("p").map_err(|_|StoreError::Integrity)?;
        let c=ConversationId::parse("chat").map_err(|_|StoreError::Integrity)?;
        mutate_existing(dir.path(),OfflineMutation::CreateProject{workspace:w.clone(),project:p.clone()}).await?;
        mutate_existing(dir.path(),OfflineMutation::CreateChat{chat:c.clone()}).await?;
        let other=WorkspaceId::parse("other").map_err(|_|StoreError::Integrity)?;
        assert!(matches!(mutate_existing(dir.path(),OfflineMutation::BindProject{chat:c.clone(),project:p.clone(),workspace:other}).await,Err(StoreError::CatalogUnavailable)));
        let bind=OfflineMutation::BindProject{chat:c.clone(),project:p.clone(),workspace:w.clone()};
        mutate_existing(dir.path(),bind.clone()).await?;
        assert!(mutate_existing(dir.path(),bind).await.is_err());
        let OfflineSnapshot::Chat{project,..}=review_existing(dir.path(),OfflineRequest::Chat{chat:c,after:0}).await?
            else{return Err(StoreError::Integrity);};
        assert_eq!(project,Some(ProjectRef{workspace:w,project:p}));Ok(())
    }
    #[tokio::test]
    async fn local_message_append_is_owner_scoped_and_duplicate_safe()->Result<()>{
        let dir=private()?;let db=Instance::initialize(dir.path()).await?;let uid=local_uid()?;
        let owner=OwnerId::parse("owner").map_err(|_|StoreError::Integrity)?;
        db.bind_local_owner(uid,&owner).await?;db.close().await;
        let chat=ConversationId::parse("chat").map_err(|_|StoreError::Integrity)?;
        let message=MessageId::parse("message").map_err(|_|StoreError::Integrity)?;
        mutate_existing(dir.path(),OfflineMutation::CreateChat{chat:chat.clone()}).await?;
        let body=String::from("Hola\n世界");
        let append=OfflineMutation::AppendUserMessage{chat:chat.clone(),message:message.clone(),body:body.clone()};
        assert!(mutate_existing(dir.path(),OfflineMutation::AppendUserMessage{chat:chat.clone(),message:message.clone(),body:" ".into()}).await.is_err());
        mutate_existing(dir.path(),append.clone()).await?;
        assert!(mutate_existing(dir.path(),append).await.is_err());
        let OfflineSnapshot::Chat{messages,..}=review_existing(dir.path(),OfflineRequest::Chat{chat:chat.clone(),after:0}).await?
            else{return Err(StoreError::Integrity);};
        assert_eq!(messages.len(),1);assert_eq!(messages[0].id,message);
        assert_eq!(messages[0].body,body);assert_eq!(messages[0].role,MessageRole::User);
        mutate_existing(dir.path(),OfflineMutation::DeleteChat{chat:chat.clone()}).await?;
        assert!(mutate_existing(dir.path(),OfflineMutation::AppendUserMessage{chat,message,body}).await.is_err());Ok(())
    }
    #[tokio::test]
    async fn retirement_and_preferences_preserve_dependencies_and_scope()->Result<()>{
        use crate::{Setting,Theme};
        let dir=private()?;let w=workspace()?;
        let db=Instance::initialize(dir.path()).await?;let uid=local_uid()?;
        let owner=OwnerId::parse("owner").map_err(|_|StoreError::Integrity)?;
        db.bind_local_owner(uid,&owner).await?;db.close().await;
        mutate_existing(dir.path(),OfflineMutation::CreateWorkspace{workspace:w.clone()}).await?;
        let p=ProjectId::parse("p").map_err(|_|StoreError::Integrity)?;
        let c=ConversationId::parse("c").map_err(|_|StoreError::Integrity)?;
        mutate_existing(dir.path(),OfflineMutation::CreateProject{workspace:w.clone(),project:p.clone()}).await?;
        mutate_existing(dir.path(),OfflineMutation::CreateChat{chat:c.clone()}).await?;
        mutate_existing(dir.path(),OfflineMutation::BindProject{chat:c.clone(),workspace:w.clone(),project:p.clone()}).await?;
        let mapping=OfflineRequest::MappingScope{workspace:w.clone(),project:Some(p.clone()),chat:Some(c.clone())};
        assert!(matches!(review_existing(dir.path(),mapping.clone()).await?,OfflineSnapshot::MappingScope{workspace,project:Some(project),chat:Some(chat)} if workspace==w&&project==p&&chat==c));
        let wrong=OfflineRequest::MappingScope{workspace:w.clone(),project:None,chat:Some(c.clone())};
        assert!(review_existing(dir.path(),wrong).await.is_err());
        let retire_p=OfflineMutation::RetireProject{workspace:w.clone(),project:p.clone()};
        let retire_w=OfflineMutation::RetireWorkspace{workspace:w.clone()};
        assert!(mutate_existing(dir.path(),retire_p.clone()).await.is_err());
        assert!(mutate_existing(dir.path(),retire_w.clone()).await.is_err());
        let scope=PreferenceScope::Project(p.clone());
        mutate_existing(dir.path(),OfflineMutation::SetPreference{scope:PreferenceScope::Workspace(w.clone()),setting:Setting::Theme(Theme::Dark)}).await?;
        mutate_existing(dir.path(),OfflineMutation::SetPreference{scope:scope.clone(),setting:Setting::Theme(Theme::Light)}).await?;
        let clear=OfflineMutation::ClearPreference{scope:scope.clone(),key:SettingKey::Theme};
        mutate_existing(dir.path(),clear.clone()).await?;mutate_existing(dir.path(),clear).await?;
        let OfflineSnapshot::Preferences{theme,..}=review_existing(dir.path(),OfflineRequest::Preferences{scope:scope.clone()}).await?
            else{return Err(StoreError::Integrity);};
        assert_eq!(theme.map(|v|(v.value,v.source)),Some((Setting::Theme(Theme::Dark),PreferenceScope::Workspace(w.clone()))));
        mutate_existing(dir.path(),OfflineMutation::DeleteChat{chat:c.clone()}).await?;
        assert!(review_existing(dir.path(),mapping).await.is_err());
        assert!(review_existing(dir.path(),OfflineRequest::Chat{chat:c,after:0}).await.is_err());
        mutate_existing(dir.path(),retire_p).await?;
        assert!(review_existing(dir.path(),OfflineRequest::MappingScope{workspace:w.clone(),project:Some(p.clone()),chat:None}).await.is_err());
        assert!(mutate_existing(dir.path(),OfflineMutation::SetPreference{scope,setting:Setting::Theme(Theme::Light)}).await.is_err());
        mutate_existing(dir.path(),retire_w).await?;
        assert!(review_existing(dir.path(),OfflineRequest::MappingScope{workspace:w.clone(),project:None,chat:None}).await.is_err());
        let OfflineSnapshot::WorkspaceCatalog{records,..}=review_existing(dir.path(),OfflineRequest::WorkspaceCatalog{after:None}).await?
            else{return Err(StoreError::Integrity);};
        assert!(records.iter().any(|r|r.id==w&&r.retired));Ok(())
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
