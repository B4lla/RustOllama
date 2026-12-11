//! Local owner-facing subagent configuration, not an execution endpoint.
use crate::parse_id;
use ai_daemon::agent_catalog::{
    nodes::NodeCommand,
    permissions::PermissionCommand,
    profiles::{ModelSelection, ProfileChange},
    remote_history::Query as RemoteStatus,
    status::StatusQuery,
};
use ai_domain::Conversation;
use ai_persistence::{Instance, StoreError};
use ai_tool_broker::Scope;
use std::{ffi::OsString, path::Path};

const HELP: &str = "ai-daemon subagents <instance-dir> <chat> <private-catalog-dir> init|list
ai-daemon subagents <instance-dir> <chat> <private-catalog-dir> create|update <expected-revision>
ai-daemon subagents <instance-dir> <chat> <private-catalog-dir> remove <expected-revision> <agent-id> --confirm
ai-daemon subagents <instance-dir> <chat> <private-catalog-dir> status [--after <run-key> | --run <run-key> [--task <task-id>] | --agent <id> [--after <run-key> <task-id>]]
ai-daemon subagents <instance-dir> <chat> <private-catalog-dir> select-model <expected-revision> <agent-id> <model-store> <manifest-sha256>
ai-daemon subagents <instance-dir> <chat> <private-catalog-dir> model <expected-revision> <agent-id> <model-store>
ai-daemon subagents <instance-dir> <chat> <private-catalog-dir> permissions <revision> <agent-id>
ai-daemon subagents <instance-dir> <chat> <private-catalog-dir> set-permissions <revision> <agent-id> --confirm <none|read|search|read search>
ai-daemon subagents <instance-dir> <chat> <private-catalog-dir> nodes
ai-daemon subagents <instance-dir> <chat> <private-catalog-dir> node <revision> <agent-id>
ai-daemon subagents <instance-dir> <chat> <private-catalog-dir> select-node <revision> <agent-id> --confirm automatic|local-cpu [host-key]
ai-daemon subagents <instance-dir> <chat> <private-catalog-dir> context-plan <revision> <agent-id> <sequence>...
ai-daemon subagents <instance-dir> <chat> <private-catalog-dir> run-local <revision> <agent-id> <model-store> <bridge-path> <bridge-sha256> <tokens> --confirm-isolated-cpu [--control-stdin] [--with-context <context-sha256> <sequence>...]
ai-daemon subagents <instance-dir> <chat> <private-catalog-dir> run-local-chain <revision> <agent-id> <model-store> <bridge-path> <bridge-sha256> <tokens-per-task> --confirm-isolated-cpu [--control-stdin] [--with-context <context-sha256> <sequence>...]
ai-daemon subagents <instance-dir> <chat> <private-catalog-dir> run-local-parent <revision> <subagent-id> <parent-agent-id> <model-store> <bridge-path> <bridge-sha256> <child-tokens> <parent-tokens> --confirm-isolated-cpu [--control-stdin] [--with-context <context-sha256> <sequence>...]
ai-daemon subagents <instance-dir> <chat> <private-catalog-dir> run-local-delegate <revision> <principal-id> <subagent-id> <model-store> <bridge-path> <bridge-sha256> <proposal-tokens> <subagent-tokens> --confirm-isolated-cpu [--control-stdin]
ai-daemon subagents <instance-dir> <chat> <private-catalog-dir> run-local-parallel <revision> <first-agent> <second-agent> <model-store> <bridge-path> <bridge-sha256> <first-tokens> <second-tokens> --confirm-isolated-cpu
ai-daemon subagents <instance-dir> <chat> <private-catalog-dir> run-remote <revision> <agent-id> <host> <port> <user> <known-hosts> <identity> <endpoint> <bridge-sha256> <tokens> --confirm-remote [--require-distinct-host]
ai-daemon subagents <instance-dir> <chat> <private-catalog-dir> run-auto <revision> <agent-id> <private-inventory.json> <tokens> --confirm-auto-remote
ai-daemon subagents <instance-dir> <chat> <private-catalog-dir> remote-status [--attempt <id> | --after <id>]
Use a separate, existing private catalog directory per chat. remote-status is offline.
run-local reads one explicit prompt line; run-local-chain reads exactly two prompt lines before dispatch.
Both use no tools and offer a separate local review for each completed task.
--control-stdin adds a task-scoped cancel command over this caller's private stream.
create and update read one AgentProfile JSON from stdin. No tasks are started.
";

enum Action {
    Profile(ProfileChange),
    Status(StatusQuery),
    RemoteStatus(RemoteStatus),
    Permissions(PermissionCommand),
    Node(NodeCommand),
    Model(ModelSelection),
    Run(crate::local_subagent::LocalRun),
    Remote(crate::remote_subagent::ProfileRemote),
    Auto(crate::remote_subagent::ProfileAuto),
    Context(crate::local_subagent_context::Plan),
}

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
    let action = if action == "status" {
        Action::Status(StatusQuery::parse(input)?)
    } else if action == "remote-status" {
        Action::RemoteStatus(RemoteStatus::parse(input)?)
    } else if action == "select-model" || action == "model" {
        Action::Model(ModelSelection::parse(action, input)?)
    } else if action == "run-local"
        || action == "run-local-chain"
        || action == "run-local-parent"
        || action == "run-local-delegate"
        || action == "run-local-parallel"
    {
        Action::Run(crate::local_subagent::LocalRun::parse(input, action)?)
    } else if action == "run-auto" {
        Action::Auto(crate::remote_subagent::ProfileAuto::parse(input)?)
    } else if action == "run-remote" {
        Action::Remote(crate::remote_subagent::ProfileRemote::parse(input)?)
    } else if action == "permissions" || action == "set-permissions" {
        Action::Permissions(PermissionCommand::parse(action, input)?)
    } else if action == "nodes" || action == "node" || action == "select-node" {
        Action::Node(NodeCommand::parse(action, input)?)
    } else if action == "context-plan" {
        Action::Context(crate::local_subagent_context::Plan::parse(input)?)
    } else {
        Action::Profile(ProfileChange::parse(
            action,
            input,
            std::io::stdin().lock(),
        )?)
    };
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
        let catalog = Path::new(catalog);
        let response = match action {
            Action::Profile(change) => serde_json::to_string(&change.apply(catalog, &scope)?)?,
            Action::Status(query) => query.read(catalog, &scope)?,
            Action::RemoteStatus(query) => query.read(catalog, &scope)?,
            Action::Permissions(command) => {
                serde_json::to_string(&command.apply(catalog, &scope)?)?
            }
            Action::Model(selection) => serde_json::to_string(&selection.apply(catalog, &scope)?)?,
            Action::Node(command) => command.apply(catalog, &scope)?,
            Action::Context(plan) => plan.preview(&db, uid, catalog, &scope).await?,
            Action::Remote(command) => command.run(catalog, &scope).await?,
            Action::Auto(command) => command.run(catalog, &scope).await?,
            Action::Run(run) => {
                run.execute(&db, uid, catalog, &scope).await?;
                return Ok(None);
            }
        };
        Ok::<_, Box<dyn std::error::Error>>(Some(response))
    }
    .await;
    db.close().await;
    if let Some(response) = result? {
        println!("{response}");
    }
    Ok(true)
}
