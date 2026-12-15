//! Diagnostic SQLite catalog only; never opens model/attachment payloads.
use crate::{parse_id, parse_number};
use ai_domain::{Project, Session, Workspace};
use ai_persistence::{InstalledModelCursor, Instance, PreferenceScope, StoreError};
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
            _ => return Err(StoreError::InvalidScope),
        }
        Ok::<(), StoreError>(())
    }
    .await;
    db.close().await;
    result?;
    Ok(true)
}
