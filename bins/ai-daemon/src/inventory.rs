//! Diagnostic SQLite catalog only; never opens model/attachment payloads.
use crate::{now_ms, parse_id, parse_number};
use ai_domain::{Project, Session, Workspace};
use ai_persistence::{ConnectorAccountKey, ConnectorCatalogState, ConnectorEnvironment, ExtensionKind,
    InstalledModelCursor, Instance, PreferenceScope, StoreError, ToolAction};
use std::{ffi::OsString, path::Path};

pub(super) async fn run(args: &[OsString]) -> Result<bool, Box<dyn std::error::Error>> {
    let [cmd, dir, rest @ ..] = args else {
        return Ok(false);
    };
    let Some(command) = cmd.to_str() else {
        return Ok(false);
    };
    if !matches!(
        (command, rest),
        ("lab-list-installed-models", [] | [_, _])
            | ("lab-list-attachment-refs", [_, _] | [_, _, _])
            | ("lab-list-extensions", [_, _] | [_, _, _])
            | ("lab-list-connector-accounts", [_, _, _] | [_, _, _, _])
            | ("lab-list-connector-tools", [_, _, _, _, _, _])
    ) {
        return Ok(false);
    }
    let dir = ai_ipc::linux::checked_directory(Path::new(dir))?;
    let uid = ai_ipc::linux::local_uid()?;
    let db = Instance::open(&dir).await?;
    let result = async {
        match (command, rest) {
            ("lab-list-installed-models", [] | [_, _]) => {
                let after = if let [model, revision] = rest {
                    Some(InstalledModelCursor {
                        id: model.to_str().ok_or(StoreError::InvalidCatalogPage)?.into(),
                        revision: parse_number(revision)?,
                    })
                } else {
                    None
                };
                let page = db
                    .list_installed_model_references(uid, after.as_ref(), 16)
                    .await?;
                for record in page.records {
                    println!(
                        "model={} revision={} weights_bytes={} metadata_only=true",
                        record.key.id, record.key.revision, record.weights_bytes
                    );
                }
                if let Some(cursor) = page.next {
                    println!("next_model={} next_revision={}", cursor.id, cursor.revision);
                }
            }
            ("lab-list-attachment-refs", [kind, id] | [kind, id, _]) => {
                let scope = match kind.to_str() {
                    Some("workspace") => PreferenceScope::Workspace(parse_id::<Workspace>(id)?),
                    Some("project") => PreferenceScope::Project(parse_id::<Project>(id)?),
                    Some("session") => PreferenceScope::Session(parse_id::<Session>(id)?),
                    _ => return Err(StoreError::InvalidScope),
                };
                let after = rest
                    .get(2)
                    .map(|id| id.to_str().ok_or(StoreError::InvalidCatalogPage))
                    .transpose()?;
                let page = db
                    .list_saved_attachment_references(uid, &scope, after, 16)
                    .await?;
                for record in page.records {
                    println!(
                        "attachment={} media={} bytes={} revoked={} metadata_only=true",
                        record.id,
                        record.media.as_str(),
                        record.bytes,
                        record.revoked_ms.is_some()
                    );
                }
                if let Some(cursor) = page.next {
                    println!("next={cursor}");
                }
            }
            ("lab-list-extensions", [kind,id] | [kind,id,_]) => {
                let scope=installation_scope(kind,id)?;
                let page=db.list_extensions(uid,&scope,cursor(rest.get(2))?,16).await?;
                for r in page.records{
                    let kind=match r.kind{ExtensionKind::Skill=>"skill",ExtensionKind::Connector=>"connector",
                        ExtensionKind::Mcp=>"mcp",ExtensionKind::Extension=>"extension"};
                    println!("installation={} kind={} revision={} activation_version={} active_revision={} retired_ms={} metadata_only=true",
                        r.id,kind,r.revision,r.activation_version,optional(r.active_revision),optional(r.retired_ms));
                }
                if let Some(next)=page.next{println!("next={next}");}
            }
            ("lab-list-connector-accounts", [kind,id,inst] | [kind,id,inst,_]) => {
                let scope=installation_scope(kind,id)?;
                let inst=inst.to_str().ok_or(StoreError::InvalidScope)?;
                let page=db.list_connector_accounts(uid,&scope,inst,cursor(rest.get(3))?,16,now_ms()?).await?;
                for r in page.records{
                    let state=match r.catalog_state{
                        ConnectorCatalogState::Missing=>"missing",ConnectorCatalogState::Reviewed=>"reviewed",
                        ConnectorCatalogState::Expired=>"expired",ConnectorCatalogState::Stale=>"stale",
                        ConnectorCatalogState::Disabled=>"disabled",ConnectorCatalogState::Revoked=>"revoked",
                    };
                    let environment=match r.environment{ConnectorEnvironment::Development=>"development",
                        ConnectorEnvironment::Test=>"test",ConnectorEnvironment::Production=>"production"};
                    println!("installation={} account={} epoch={} environment={} bound_ms={} revoked_ms={} catalog_revision={} catalog_expires_ms={} catalog_state={} metadata_only=true",
                        r.key.installation,r.key.account,r.key.epoch,environment,r.bound_ms,optional(r.revoked_ms),
                        r.catalog_revision,optional(r.catalog_expires_ms),state);
                }
                if let Some(next)=page.next{println!("next={next}");}
            }
            ("lab-list-connector-tools", [kind,id,inst,account,epoch,revision]) => {
                let scope=installation_scope(kind,id)?;
                let key=ConnectorAccountKey{installation:inst.to_str().ok_or(StoreError::InvalidScope)?.into(),
                    account:account.to_str().ok_or(StoreError::InvalidScope)?.into(),epoch:parse_number(epoch)?};
                let revision:u64=parse_number(revision)?;
                if revision==0{return Err(StoreError::ExtensionTransition);}
                // Never fall back to a newly published catalog if the
                // operator selected a different revision in the inventory.
                let now=now_ms()?;
                let saved=db.read_connector_catalog(uid,&scope,&key,now).await?
                    .filter(|s|s.key.revision==revision).ok_or(StoreError::ExtensionTransition)?;
                println!("installation={} account={} epoch={} catalog_revision={} catalog_expires_ms={} metadata_only=true",
                    key.installation,key.account,key.epoch,revision,saved.expires_ms);
                for t in saved.tools{
                    println!("tool={} action={} metadata_only=true",t.id,action(t.action));
                }
            }
            _ => return Err(StoreError::InvalidScope),
        }
        Ok::<(), StoreError>(())
    }
    .await;
    db.close().await;
    result?;
    Ok(true)
}

fn installation_scope(kind:&OsString,id:&OsString)->Result<PreferenceScope,StoreError>{
    match kind.to_str(){
        Some("global") if id=="global"=>Ok(PreferenceScope::Global),
        Some("workspace")=>Ok(PreferenceScope::Workspace(parse_id::<Workspace>(id)?)),
        Some("project")=>Ok(PreferenceScope::Project(parse_id::<Project>(id)?)),
        _=>Err(StoreError::InvalidScope),
    }
}
fn cursor(raw:Option<&OsString>)->Result<Option<&str>,StoreError>{
    raw.map(|s|s.to_str().ok_or(StoreError::InvalidCatalogPage)).transpose()
}
fn optional(value:Option<u64>)->String{
    value.map_or_else(||"none".into(),|v|v.to_string())
}
fn action(value:ToolAction)->&'static str{
    match value{ToolAction::Read=>"read",ToolAction::Write=>"write",ToolAction::Execute=>"execute",
        ToolAction::Network=>"network",ToolAction::Credential=>"credential",ToolAction::Delete=>"delete",
        ToolAction::GitMutation=>"git_mutation",ToolAction::Install=>"install"}
}
