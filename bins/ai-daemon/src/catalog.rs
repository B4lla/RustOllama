//! Offline catalog commands. No paths or external effects.
use crate::parse_id;
use ai_domain::{Conversation, Project, ProjectId, Session, Workspace, WorkspaceId};
use ai_persistence::{Instance, MAX_PROJECT_NAME_BYTES, StoreError};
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
        ("lab-create-workspace", [_])
            | ("lab-create-project", [_, _])
            | ("lab-rename-project", [_])
            | ("lab-list-named-projects", [_] | [_, _])
            | ("lab-bind-project", [_, _])
            | ("lab-retire-workspace", [_, _])
            | ("lab-retire-project", [_, _])
            | ("lab-list-workspaces", [] | [_])
            | ("lab-list-projects", [_] | [_, _])
            | ("lab-chat-project", [_])
            | ("lab-session-project", [_])
    ) {
        return Ok(false);
    }
    let name = if command == "lab-rename-project" {
        Some(crate::history::read_label(
            MAX_PROJECT_NAME_BYTES,
            StoreError::InvalidProjectName,
        )?)
    } else {
        None
    };
    let dir = ai_ipc::linux::checked_directory(Path::new(dir))?;
    let uid = ai_ipc::linux::local_uid()?;
    let mut db = Instance::open(&dir).await?;
    let result = async {
        match (command, rest) {
            ("lab-create-workspace", [id]) => {
                db.create_workspace(uid, &parse_id::<Workspace>(id)?)
                    .await?
            }
            ("lab-create-project", [id, workspace]) => {
                db.create_project(
                    uid,
                    &parse_id::<Project>(id)?,
                    &parse_id::<Workspace>(workspace)?,
                )
                .await?
            }
            ("lab-rename-project", [id]) => {
                db.rename_project(
                    uid,
                    &parse_id::<Project>(id)?,
                    name.as_deref().ok_or(StoreError::InvalidProjectName)?,
                )
                .await?;
                println!("renamed");
            }
            ("lab-bind-project", [chat, project]) => {
                db.bind_conversation_project(
                    uid,
                    &parse_id::<Conversation>(chat)?,
                    &parse_id::<Project>(project)?,
                )
                .await?
            }
            ("lab-retire-workspace", [id, confirm]) if confirm == "--confirm" => {
                db.retire_workspace(uid, &parse_id::<Workspace>(id)?)
                    .await?
            }
            ("lab-retire-project", [id, confirm]) if confirm == "--confirm" => {
                db.retire_project(uid, &parse_id::<Project>(id)?).await?
            }
            ("lab-list-workspaces", [] | [_]) => {
                let after: Option<WorkspaceId> = rest.first().map(parse_id).transpose()?;
                for row in db.list_workspaces(uid, after.as_ref(), 16).await? {
                    println!("workspace={} retired={}", row.id.as_str(), row.retired);
                }
            }
            ("lab-list-projects" | "lab-list-named-projects", [workspace] | [workspace, _]) => {
                let after: Option<ProjectId> = rest.get(1).map(parse_id).transpose()?;
                for row in db
                    .list_projects(uid, &parse_id::<Workspace>(workspace)?, after.as_ref(), 16)
                    .await?
                {
                    if command == "lab-list-named-projects" {
                        println!(
                            "project={} workspace={} retired={} display_name={}",
                            row.id.as_str(),
                            row.workspace.as_str(),
                            row.retired,
                            row.display_name.escape_default()
                        );
                    } else {
                        println!(
                            "project={} workspace={} retired={}",
                            row.id.as_str(),
                            row.workspace.as_str(),
                            row.retired
                        );
                    }
                }
            }
            ("lab-chat-project" | "lab-session-project", [id]) => {
                let reference = if command == "lab-chat-project" {
                    db.conversation_project(uid, &parse_id::<Conversation>(id)?)
                        .await?
                } else {
                    db.session_project(uid, &parse_id::<Session>(id)?).await?
                };
                if let Some(row) = reference {
                    println!(
                        "workspace={} project={}",
                        row.workspace.as_str(),
                        row.project.as_str()
                    );
                } else {
                    println!("reference=none");
                }
            }
            _ => return Err(StoreError::CatalogUnavailable),
        }
        Ok::<(), StoreError>(())
    }
    .await;
    db.close().await;
    result?;
    Ok(true)
}
