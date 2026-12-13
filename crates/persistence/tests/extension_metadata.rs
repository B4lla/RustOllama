use ai_domain::{ConversationId,CorrelationId,Origin,OwnerId,RunEvent,RunEventInput,RunId,RunState,SessionId,Version,WorkspaceId};
use ai_persistence::*;
use std::error::Error;
type TestResult=std::result::Result<(),Box<dyn Error>>;
const UID:u32=42;
const H:[u8;32]=[7;32];
async fn fixture()->std::result::Result<(tempfile::TempDir,Instance),Box<dyn Error>> {
    let dir=tempfile::tempdir()?;
    #[cfg(unix)] {use std::{fs,os::unix::fs::PermissionsExt};fs::set_permissions(dir.path(),fs::Permissions::from_mode(0o700))?;}
    let mut db=Instance::initialize(dir.path()).await?;
    db.bind_local_owner(UID,&OwnerId::parse("alice")?).await?;
    for w in ["w","other"] {db.create_workspace(UID,&WorkspaceId::parse(w)?).await?;}
    db.create_conversation(UID,&ConversationId::parse("chat")?,100).await?;
    for s in ["s","other"] {db.create_session(UID,&SessionId::parse(s)?,&ConversationId::parse("chat")?,101).await?;}
    add_run(&mut db,"run",102).await?;
    Ok((dir,db))
}
async fn add_run(db:&mut Instance,id:&str,at:u64)->TestResult {
    let event=RunEvent::new(RunEventInput{owner:OwnerId::parse("alice")?,run:RunId::parse(id)?,correlation:CorrelationId::parse("corr")?,version:Version::V1,sequence:1,created_ms:at,timestamp_ms:at,origin:Origin::Local,state:RunState::Queued})?;
    db.append_session_start(UID,&SessionId::parse("s")?,&event).await?;Ok(())
}
fn manifest()->ExtensionRevisionDraft {
    ExtensionRevisionDraft{version_label:"v1".into(),manifest:ScheduleArtifact{id:"manifest".into(),hash:H},permissions_hash:H,review_ref:"review".into()}
}
async fn install(db:&mut Instance,scope:&PreferenceScope,id:&str,kind:ExtensionKind)->TestResult {
    db.record_cas_reference(UID,scope,&CasObject{namespace:CasNamespace::Artifact,id:"manifest".into()},BlobMetadata{hash:H,bytes:10,committed_ms:104},104,false).await?;
    db.record_extension(UID,scope,&ExtensionDraft{id:id.into(),kind,origin_ref:"origin".into()},105).await?;
    db.append_extension_revision(UID,scope,id,0,&manifest(),106).await?;
    db.set_extension_activation(UID,scope,id,0,Some(1),107).await?;Ok(())
}
#[tokio::test]
async fn skill_exact_selection_activation_and_retirement() -> TestResult {
    let (dir,mut db)=fixture().await?;
    let scope=PreferenceScope::Global;
    let session=PreferenceScope::Session(SessionId::parse("s")?);
    install(&mut db,&scope,"skill",ExtensionKind::Skill).await?;
    assert_eq!(db.set_skill_selection(UID,&session,"skill",0,1,SkillMode::Manual,108).await?,1);
    assert_eq!(db.current_skill_selection(UID,&session,"skill",108).await?.ok_or(StoreError::Integrity)?.mode,SkillMode::Manual);
    assert!(db.set_skill_selection(UID,&session,"skill",0,1,SkillMode::Auto,109).await.is_err());
    assert_eq!(db.append_extension_revision(UID,&scope,"skill",1,&manifest(),110).await?,2);
    assert_eq!(db.set_extension_activation(UID,&scope,"skill",1,Some(2),111).await?,2);
    assert!(db.current_skill_selection(UID,&session,"skill",111).await?.is_none());
    assert!(db.retire_extension(UID,&scope,"skill",2,112).await.is_err());
    db.set_extension_activation(UID,&scope,"skill",2,None,112).await?;
    db.retire_extension(UID,&scope,"skill",3,113).await?;
    assert!(db.tombstone_cas_reference(UID,&scope,&CasObject{namespace:CasNamespace::Artifact,id:"manifest".into()},H,114).await.is_err());
    db.close().await;
    let db=Instance::open(dir.path()).await?;
    let page=db.list_extensions(UID,&scope,None,10).await?;
    assert_eq!(page.records[0].retired_ms,Some(113));
    assert_eq!(page.records[0].revision,2);db.close().await;Ok(())
}
#[tokio::test]
async fn connector_catalog_epoch_ttl_and_scope() -> TestResult {
    let (_dir,mut db)=fixture().await?;
    let scope=PreferenceScope::Workspace(WorkspaceId::parse("w")?);
    let other=PreferenceScope::Workspace(WorkspaceId::parse("other")?);
    install(&mut db,&scope,"inst",ExtensionKind::Mcp).await?;
    let account=db.record_connector_account(UID,&scope,"inst","acc",0,ConnectorEnvironment::Test,"vault-ref",108).await?;
    let t=CatalogTool{id:"tool".into(),schema_hash:H,action:ToolAction::Read};
    let mut d=CatalogDraft{installation_revision:1,hash:H,expires_ms:200,tools:vec![t.clone(),t.clone()]};
    assert!(db.append_connector_catalog(UID,&scope,&account,0,&d,109).await.is_err());
    let _=d.tools.pop();
    let key=db.append_connector_catalog(UID,&scope,&account,0,&d,109).await?;
    assert_eq!(db.read_connector_catalog(UID,&scope,&account,199).await?.ok_or(StoreError::Integrity)?.tools,vec![t]);
    assert!(db.read_connector_catalog(UID,&scope,&account,200).await?.is_none());
    assert!(db.set_tool_exposure(UID,&other,&key,"tool",0,ExposureMode::OnDemand,110).await.is_err());
    assert_eq!(db.set_tool_exposure(UID,&scope,&key,"tool",0,ExposureMode::OnDemand,110).await?,1);
    assert!(db.current_tool_exposure(UID,&scope,&key,"tool",110).await?.is_some());
    let key2=db.append_connector_catalog(UID,&scope,&account,1,&d,111).await?;
    assert!(db.current_tool_exposure(UID,&scope,&key,"tool",111).await?.is_none());
    db.set_tool_exposure(UID,&scope,&key2,"tool",0,ExposureMode::OnDemand,112).await?;
    db.revoke_connector_account(UID,&scope,&account,113).await?;
    assert!(db.current_tool_exposure(UID,&scope,&key2,"tool",113).await?.is_none());
    assert!(db.append_connector_catalog(UID,&scope,&account,2,&d,114).await.is_err());
    let newer=db.record_connector_account(UID,&scope,"inst","acc",1,ConnectorEnvironment::Test,"new-ref",114).await?;
    assert_eq!(newer.epoch,2);
    assert!(db.read_connector_catalog(UID,&scope,&newer,115).await?.is_none());
    db.close().await;Ok(())
}
