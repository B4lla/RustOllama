//! Local owner-facing subagent configuration, not an execution endpoint.
use crate::parse_id;
use ai_daemon::agent_catalog::profiles::ProfileChange;
use ai_domain::Conversation;
use ai_persistence::{Instance, StoreError};
use ai_tool_broker::Scope;
use std::{ffi::OsString, path::Path};

const HELP: &str = "ai-daemon subagents <instance-dir> <chat> <private-catalog-dir> init|list
ai-daemon subagents <instance-dir> <chat> <private-catalog-dir> create|update <expected-revision>
ai-daemon subagents <instance-dir> <chat> <private-catalog-dir> remove <expected-revision> <agent-id> --confirm
Linux offline. Use a separate, existing private catalog directory per chat.
create and update read one AgentProfile JSON from stdin. No tasks are started.
";

pub(super) async fn run(args: &[OsString]) -> Result<bool, Box<dyn std::error::Error>> {
    let [cmd, args @ ..] = args else {
        return Ok(false);
    };
    if cmd != "subagents" {
        return Ok(false);
    }
    if args == ["--help"] {
        print!("{HELP}");
        return Ok(true);
    }
    let [dir, chat, catalog, action, input @ ..] = args else {
        return Err(StoreError::InvalidEvent.into());
    };
    let change = ProfileChange::parse(action, input, std::io::stdin().lock())?;
    let chat = parse_id::<Conversation>(chat)?;
    let dir = ai_ipc::linux::checked_directory(Path::new(dir))?;
    let uid = ai_ipc::linux::local_uid()?;
    let db = Instance::open(&dir).await?;
    let result = async {
        let (owner, project) = db
            .live_subagent_scope(uid, &chat)
            .await?
            .ok_or(StoreError::CatalogUnavailable)?;
        let scope = Scope {
            owner,
            workspace: project.workspace,
            project: Some(project.project),
            conversation: Some(chat),
        };
        let response = change.apply(Path::new(catalog), &scope)?;
        Ok::<_, Box<dyn std::error::Error>>(serde_json::to_string(&response)?)
    }
    .await;
    db.close().await;
    println!("{}", result?);
    Ok(true)
}
