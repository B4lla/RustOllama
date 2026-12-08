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
fn provider(id:&str,billing:BillingKind)->ProviderAccountDraft {ProviderAccountDraft{id:id.into(),provider:ProviderKind::Codex,billing,vault_ref:Some("vault-ref".into())}}
fn capability()->CapabilityDraft {CapabilityDraft{adapter_version:"adapter".into(),hash:H,expires_ms:Some(200)}}
#[tokio::test]
async fn provider_paid_block_stale_capability_and_epoch_revocation() -> TestResult {
    let (dir,mut db)=fixture().await?;
    let s=SessionId::parse("s")?;
    let paid=db.record_provider_account(UID,&provider("paid",BillingKind::Api),0,105).await?;
    db.append_provider_capability(UID,&paid,0,&capability(),106).await?;
    assert!(db.bind_provider_session(UID,&s,&paid,1,"thread",107).await.is_err());
    let k=db.record_provider_account(UID,&provider("sub",BillingKind::Subscription),0,105).await?;
    db.append_provider_capability(UID,&k,0,&capability(),106).await?;
    db.append_provider_capability(UID,&k,1,&capability(),107).await?;
    assert!(db.bind_provider_session(UID,&s,&k,1,"thread",108).await.is_err());
    db.bind_provider_session(UID,&s,&k,2,"thread",108).await?;
    let r=RunId::parse("run")?;
    assert!(db.bind_provider_turn(UID,&s,&r,&k,1,"turn",109).await.is_err());
    db.bind_provider_turn(UID,&s,&r,&k,2,"turn",109).await?;
    db.revoke_provider_account(UID,&k,110).await?;
    add_run(&mut db,"later",111).await?;
    assert!(db.bind_provider_turn(UID,&s,&RunId::parse("later")?,&k,2,"turn2",112).await.is_err());
    let newer=db.record_provider_account(UID,&provider("sub",BillingKind::Subscription),1,112).await?;
    assert_eq!(newer.epoch,2);
    db.close().await;
    let db=Instance::open(dir.path()).await?;
    assert!(db.current_provider_capability(UID,&k,113).await?.is_none());
    assert_eq!(db.read_provider_binding(UID,&s).await?.ok_or(StoreError::Integrity)?.account,k);
    let first=db.list_provider_accounts(UID,None,1).await?;
    assert!(first.next.is_some());
    assert_eq!(db.list_provider_accounts(UID,first.next.as_ref(),10).await?.records.len(),2);
    db.close().await;Ok(())
}
#[tokio::test]
async fn usage_unknown_is_not_zero_and_exact_session() -> TestResult {
    let (_dir,mut db)=fixture().await?;
    let s=SessionId::parse("s")?;let r=RunId::parse("run")?;
    let k=db.record_provider_account(UID,&provider("sub",BillingKind::Subscription),0,105).await?;
    db.append_provider_capability(UID,&k,0,&capability(),106).await?;
    db.bind_provider_session(UID,&s,&k,1,"thread",107).await?;
    db.bind_provider_turn(UID,&s,&r,&k,1,"turn",108).await?;
    let mut d=UsageDraft{metric:UsageMetric::Input,observation:TokenObservation::Unknown,evidence_ref:"evidence".into()};
    assert_eq!(db.append_provider_usage(UID,&s,&r,0,&d,109).await?,1);
    d.observation=TokenObservation::Measured(0);
    assert!(db.append_provider_usage(UID,&s,&r,0,&d,110).await.is_err());
    assert!(db.append_provider_usage(UID,&SessionId::parse("other")?,&r,1,&d,110).await.is_err());
    assert_eq!(db.append_provider_usage(UID,&s,&r,1,&d,110).await?,2);
    let first=db.list_provider_usage(UID,&s,&r,0,1).await?;
    assert_eq!(first.records[0].observation,TokenObservation::Unknown);
    assert_eq!(db.list_provider_usage(UID,&s,&r,first.next.ok_or(StoreError::Integrity)?,1).await?.records[0].observation,TokenObservation::Measured(0));
    db.close().await;Ok(())
}

#[tokio::test]
async fn context_toolset_exact_exposure_schema_budget_and_revocation()->TestResult{
    use sha2::{Digest,Sha256};
    let (_dir,mut db)=fixture().await?;let global=PreferenceScope::Global;
    let s=SessionId::parse("s")?;let scope=PreferenceScope::Session(s.clone());
    install(&mut db,&global,"inst",ExtensionKind::Mcp).await?;
    let account=db.record_connector_account(UID,&global,"inst","acc",0,ConnectorEnvironment::Test,"vault-ref",108).await?;
    let schema=r#"{"type":"object","properties":{}}"#;let hash:[u8;32]=Sha256::digest(schema.as_bytes()).into();
    let tools=["always","find_alpha","find_beta","find_hidden","find_unset"].iter().map(|id|CatalogTool{id:(*id).into(),schema_hash:hash,action:ToolAction::Read}).collect();
    let d=CatalogDraft{installation_revision:1,hash:H,expires_ms:200,tools};
    let key=db.append_connector_catalog(UID,&global,&account,0,&d,109).await?;
    db.set_tool_exposure(UID,&scope,&key,"always",0,ExposureMode::AlwaysExposed,110).await?;
    db.set_tool_exposure(UID,&scope,&key,"find_alpha",0,ExposureMode::OnDemand,110).await?;
    db.set_tool_exposure(UID,&scope,&key,"find_beta",0,ExposureMode::OnDemand,110).await?;
    db.set_tool_exposure(UID,&scope,&key,"find_hidden",0,ExposureMode::Off,110).await?;
    db.set_tool_exposure(UID,&global,&key,"find_unset",0,ExposureMode::AlwaysExposed,110).await?;
    let catalogs=[key.clone()];
    let base=db.select_context_toolset(UID,&s,&catalogs,None,8,111).await?;
    assert_eq!(base.tools().len(),1);assert_eq!(base.tools()[0].tool.id,"always");
    let selected=db.select_context_toolset(UID,&s,&catalogs,Some("FIND"),2,111).await?;
    assert_eq!(selected.tools().iter().map(|t|t.tool.id.as_str()).collect::<Vec<_>>(),vec!["always","find_alpha"]);
    assert_eq!(selected.omitted_on_demand(),1);assert_ne!(base.fingerprint(),selected.fingerprint());
    assert_eq!(db.materialize_context_toolset(UID,&s,&selected,&[schema,schema],1000,112).await?.len(),2);
    assert!(db.materialize_context_toolset(UID,&s,&selected,&[schema],1000,112).await.is_err());
    assert!(db.materialize_context_toolset(UID,&s,&selected,&[schema,"{}"],1000,112).await.is_err());
    assert!(db.materialize_context_toolset(UID,&s,&selected,&[schema,schema],1,112).await.is_err());
    assert!(db.materialize_context_toolset(UID,&SessionId::parse("other")?,&selected,&[schema,schema],1000,112).await.is_err());
    db.set_tool_exposure(UID,&scope,&key,"find_alpha",1,ExposureMode::Off,113).await?;
    assert!(db.materialize_context_toolset(UID,&s,&selected,&[schema,schema],1000,113).await.is_err());
    db.set_tool_exposure(UID,&scope,&key,"find_beta",1,ExposureMode::AlwaysExposed,114).await?;
    assert!(db.select_context_toolset(UID,&s,&catalogs,None,1,114).await.is_err());
    let selected=db.select_context_toolset(UID,&s,&catalogs,None,2,114).await?;
    assert!(db.materialize_context_toolset(UID,&s,&selected,&[schema,schema],1000,113).await.is_err());
    assert!(db.materialize_context_toolset(UID,&s,&selected,&[schema,schema],1000,200).await.is_err());
    db.revoke_connector_account(UID,&global,&account,115).await?;
    assert!(db.materialize_context_toolset(UID,&s,&selected,&[schema,schema],1000,115).await.is_err());
    db.close().await;Ok(())
}

fn physical_limits()->CasPhysicalLimits{CasPhysicalLimits{max_blob_bytes:65536,max_committed_bytes:262144,max_entries:32}}
fn digest(bytes:&[u8])->[u8;32]{use sha2::{Digest,Sha256};Sha256::digest(bytes).into()}
#[test]
fn flat_skill_profile_and_schema_guards()->TestResult{
    let valid="---\nname: build-check\ndescription: Check the build\n---\nInspect local results.\n";
    assert_eq!(parse_flat_skill_document(valid)?.name,"build-check");
    assert_eq!(parse_flat_skill_document(&valid.replace("\n","\r\n"))?.description,"Check the build");
    for invalid in [
        "---\nname: build-check\nname: other\ndescription: Test\n---\nBody",
        "---\nname: Bad_Name\ndescription: Test\n---\nBody",
        "---\nname: build-check\ndescription: |\n  Test\n---\nBody",
        "---\nname: build-check\ndescription: Test\n---\n",
    ]{assert!(parse_flat_skill_document(invalid).is_err());}
    assert!(validate_schema_document(r#"{"type":"object","properties":{"id":{"type":"string"}}}"#).is_ok());
    assert!(validate_schema_document(r#"{"$ref":"#/$defs/item"}"#).is_ok());
    for invalid in [r#"[]"#,r#"{"type":"object","type":"string"}"#,r#"{"a":{"x":1,"x":2}}"#,r#"{"$ref":"https://example.invalid/schema"}"#,r#"{"$dynamicRef":5}"#,r#"{"$id":"https://example.invalid/"}"#,r#"{} {}"#]{
        assert!(validate_schema_document(invalid).is_err());
    }
    let deep=format!("{}0{}","{\"a\":".repeat(34),"}".repeat(34));
    assert!(validate_schema_document(&deep).is_err());
    Ok(())
}
#[tokio::test]
async fn physical_skill_revisions_and_session_selection()->TestResult{
    let (dir,mut db)=fixture().await?;let global=PreferenceScope::Global;
    let s=SessionId::parse("s")?;let session=PreferenceScope::Session(s.clone());
    db.record_extension(UID,&global,&ExtensionDraft{id:"skill".into(),kind:ExtensionKind::Skill,origin_ref:"origin".into()},104).await?;
    let source="---\nname: build-check\ndescription: Check the build\n---\nReview results.\n";
    let mut d=ExtensionRevisionDraft{version_label:"v1".into(),manifest:ScheduleArtifact{id:"skill-v1".into(),hash:digest(source.as_bytes())},permissions_hash:H,review_ref:"review".into()};
    assert!(db.import_skill_revision(UID,&global,"skill",0,&d,"bad",105,physical_limits()).await.is_err());
    assert_eq!(db.import_skill_revision(UID,&global,"skill",0,&d,source,105,physical_limits()).await?,1);
    assert!(db.current_skill_content_key(UID,&s,"skill",105).await.is_err());
    db.set_extension_activation(UID,&global,"skill",0,Some(1),106).await?;
    db.set_skill_selection(UID,&session,"skill",0,1,SkillMode::Manual,107).await?;
    let key=db.current_skill_content_key(UID,&s,"skill",108).await?;
    assert_eq!(db.load_skill_content(UID,&s,&key,SkillLoadMode::Manual,4096,108).await?.source(),source);
    assert!(db.load_skill_content(UID,&s,&key,SkillLoadMode::Suggested,4096,108).await.is_err());
    assert!(db.load_skill_content(UID,&s,&key,SkillLoadMode::Manual,1,108).await.is_err());
    db.set_skill_selection(UID,&session,"skill",1,1,SkillMode::Auto,109).await?;
    assert!(db.load_skill_content(UID,&s,&key,SkillLoadMode::Manual,4096,109).await.is_err());
    let key=db.current_skill_content_key(UID,&s,"skill",109).await?;
    assert_eq!(db.load_skill_content(UID,&s,&key,SkillLoadMode::Suggested,4096,109).await?.metadata().name,"build-check");
    let other=SessionId::parse("other")?;
    db.set_skill_selection(UID,&PreferenceScope::Session(other.clone()),"skill",0,1,SkillMode::Auto,109).await?;
    assert!(db.load_skill_content(UID,&other,&key,SkillLoadMode::Manual,4096,109).await.is_err());
    let source2=source.replace("Review results.","Review exact evidence.");
    d.manifest=ScheduleArtifact{id:"skill-v2".into(),hash:digest(source2.as_bytes())};d.version_label="v2".into();
    db.import_skill_revision(UID,&global,"skill",1,&d,&source2,110,physical_limits()).await?;
    db.set_extension_activation(UID,&global,"skill",1,Some(2),111).await?;
    assert!(db.load_skill_content(UID,&s,&key,SkillLoadMode::Manual,4096,111).await.is_err());
    db.set_skill_selection(UID,&session,"skill",2,2,SkillMode::Manual,112).await?;
    let key=db.current_skill_content_key(UID,&s,"skill",112).await?;
    db.close().await;let db=Instance::open(dir.path()).await?;
    assert_eq!(db.load_skill_content(UID,&s,&key,SkillLoadMode::Manual,4096,113).await?.source(),source2);
    db.close().await;Ok(())
}
#[tokio::test]
async fn stored_schema_exact_catalog_and_revocation()->TestResult{
    let (dir,mut db)=fixture().await?;let global=PreferenceScope::Global;
    let s=SessionId::parse("s")?;let session=PreferenceScope::Session(s.clone());
    install(&mut db,&global,"inst",ExtensionKind::Mcp).await?;
    let account=db.record_connector_account(UID,&global,"inst","acc",0,ConnectorEnvironment::Test,"vault-ref",108).await?;
    let schema=r#"{"type":"object","properties":{"id":{"type":"string"}}}"#;let hash=digest(schema.as_bytes());
    let d=CatalogDraft{installation_revision:1,hash:H,expires_ms:200,tools:vec![CatalogTool{id:"find".into(),schema_hash:hash,action:ToolAction::Read}]};
    let key=db.append_connector_catalog(UID,&global,&account,0,&d,109).await?;
    db.set_tool_exposure(UID,&session,&key,"find",0,ExposureMode::AlwaysExposed,110).await?;
    let sel=db.select_context_toolset(UID,&s,&[key.clone()],None,1,110).await?;
    assert!(db.load_context_toolset(UID,&s,&sel,1024,110).await.is_err());
    let draft=ConnectorSchemaDraft{tool_id:"find".into(),artifact_id:"schema-find".into()};
    assert!(db.import_connector_schema(UID,&global,&key,&draft,"{}",111,physical_limits()).await.is_err());
    db.import_connector_schema(UID,&global,&key,&draft,schema,111,physical_limits()).await?;
    assert!(db.import_connector_schema(UID,&global,&key,&draft,schema,112,physical_limits()).await.is_err());
    assert!(db.load_context_toolset(UID,&s,&sel,1024,110).await.is_err());
    assert_eq!(db.load_context_toolset(UID,&s,&sel,1024,112).await?[0].schema(),schema);
    assert!(db.load_context_toolset(UID,&s,&sel,1,112).await.is_err());
    assert!(db.tombstone_cas_reference(UID,&global,&CasObject{namespace:CasNamespace::Artifact,id:draft.artifact_id},hash,113).await.is_err());
    db.close().await;let mut db=Instance::open(dir.path()).await?;
    assert_eq!(db.load_context_toolset(UID,&s,&sel,1024,114).await?.len(),1);
    db.revoke_connector_account(UID,&global,&account,115).await?;
    assert!(db.load_context_toolset(UID,&s,&sel,1024,115).await.is_err());
    db.close().await;Ok(())
}
