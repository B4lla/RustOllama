//! Windows parent-owned daemon bridge. No public socket, no fake UID.
//! The existing GUI owns this process and its descendants.
use super::{Command, MAX_COMMAND, MAX_REQUESTS, Request, checked_file};
use crate::browser_local::{failure, root};
use ai_ipc::browser::{self, Code, Operation, Reply, Request as Wire};
use serde_json::{Value, json};
use std::{
    ffi::OsStr,
    io::{self, BufRead, Read, Write},
    path::Path,
    process::{Child, ChildStdin, ChildStdout, Command as Process, Stdio},
};

struct Owned {
    child: Child,
    input: Option<ChildStdin>,
    output: ChildStdout,
    sequence: u64,
    revision: u64,
    handle: u64,
    confirmation_enabled: bool,
}
impl Drop for Owned {
    fn drop(&mut self) {
        self.input.take();
        // This is the exact child process, not a discovered PID. No detached
        // model/renderer is launched by this offline daemon.
        if !matches!(self.child.try_wait(), Ok(Some(_))) {
            let _ = self.child.kill();
        }
        let _ = self.child.wait();
    }
}
impl Owned {
    fn launch(exe: &OsStr, hash: &OsStr, helper: Option<(&OsStr, &OsStr)>) -> io::Result<Self> {
        let exe = crate::browser_owner::reviewed_exe(exe, hash)?;
        let mut command = Process::new(&exe);
        command
            .arg("lab-browser-owned")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .env_clear();
        if let Some((helper, hash)) = helper {
            let helper = crate::browser_owner::reviewed_exe(helper, hash)?;
            command.arg(helper).arg(hash);
        }
        if let Some(parent) = exe.parent() {
            command.current_dir(parent);
        }
        for name in [
            "SystemRoot",
            "WINDIR",
            "TEMP",
            "TMP",
            "DOTNET_ROOT",
            "DOTNET_ROOT_X64",
            "DOTNET_ROOT_ARM64",
        ] {
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
        }
        let mut child = command.spawn()?;
        let (Some(input), Some(output)) = (child.stdin.take(), child.stdout.take()) else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(failure("daemon pipes unavailable"));
        };
        let mut owned = Self {
            child,
            input: Some(input),
            output,
            sequence: 1,
            revision: 0,
            handle: 0,
            confirmation_enabled: false,
        };
        let reply = owned.call(Wire {
            operation: Operation::Attach as i32,
            session: "owned-session".into(),
            ..Default::default()
        })?;
        if reply.code != Code::Ok as i32 || reply.handle != 1 || reply.revision != 0 {
            return Err(failure("daemon attach rejected"));
        }
        let info: Value = serde_json::from_slice(&reply.data)?;
        if info["type"] != "browser_attached"
            || info["mode"] != "owned_offline"
            || info["network_authorized"] != false
            || info["approval_authorized"] != helper.is_some()
        {
            return Err(failure("daemon capability mismatch"));
        }
        owned.confirmation_enabled = helper.is_some();
        owned.handle = reply.handle;
        Ok(owned)
    }
    fn prepare(&self, mut wire: Wire) -> Wire {
        wire.version = browser::VERSION;
        wire.sequence = self.sequence;
        wire.handle = self.handle;
        wire.revision = self.revision;
        wire
    }
    fn call(&mut self, wire: Wire) -> io::Result<Reply> {
        let wire = self.prepare(wire);
        browser::write_owned_request(
            self.input
                .as_mut()
                .ok_or_else(|| failure("daemon input closed"))?,
            &wire,
        )
        .map_err(io::Error::other)?;
        let reply =
            browser::read_owned_reply(&mut self.output, self.sequence).map_err(io::Error::other)?;
        self.sequence = self
            .sequence
            .checked_add(1)
            .ok_or_else(|| failure("sequence exhausted"))?;
        if reply.code == Code::Ok as i32
            && ((self.handle != 0 && reply.handle != self.handle)
                || reply.revision < self.revision
                || reply.revision > self.revision.saturating_add(1))
        {
            return Err(failure("daemon response identity mismatch"));
        }
        if reply.code == Code::Ok as i32 {
            self.revision = reply.revision;
        }
        Ok(reply)
    }
}
fn request(root: &Path, cmd: Command) -> io::Result<Wire> {
    let mut wire = Wire::default();
    let op = match cmd {
        Command::Tabs {} => Operation::Tabs,
        Command::OpenTab {} => Operation::OpenTab,
        Command::SelectTab { tab } => {
            wire.tab = tab;
            Operation::SelectTab
        }
        Command::CloseTab { tab } => {
            wire.tab = tab;
            Operation::CloseTab
        }
        Command::Back {} => Operation::Back,
        Command::Forward {} => Operation::Forward,
        Command::Reset {} => Operation::Reset,
        Command::Page { start, count } => {
            wire.start = u32::try_from(start).map_err(io::Error::other)?;
            wire.count = u32::try_from(count).map_err(io::Error::other)?;
            Operation::Page
        }
        Command::Excerpt { start, count } => {
            wire.start = u32::try_from(start).map_err(io::Error::other)?;
            wire.count = u32::try_from(count).map_err(io::Error::other)?;
            Operation::Excerpt
        }
        Command::FindSource { query } => {
            wire.query = query;
            Operation::Find
        }
        Command::Fragments { query } => {
            wire.query = query;
            Operation::Fragments
        }
        Command::Fragment { index } => {
            wire.tab = u64::try_from(index).map_err(io::Error::other)?;
            Operation::Fragment
        }
        Command::SelectResult { index } => {
            wire.tab = u64::try_from(index).map_err(io::Error::other)?;
            Operation::SelectResult
        }
        Command::PreviewFrame { start } => {
            wire.start = u32::try_from(start).map_err(io::Error::other)?;
            Operation::PreviewFrame
        }
        Command::StaticFrame {} => Operation::StaticFrame,
        Command::IsolatedHtmlFrame {} => Operation::IsolatedHtmlFrame,
        Command::ContextItems {} => Operation::ContextInventory,
        Command::ContextRemove { snapshot, ids } => {
            wire.context_snapshot = snapshot;
            wire.context_ids = ids;
            Operation::RemoveContext
        }
        Command::ContextClear { snapshot } => {
            wire.context_snapshot = snapshot;
            Operation::ClearContext
        }
        Command::DisableContext {} => Operation::DisableContext,
        Command::ContextAddLines { start, count } => {
            wire.start = u32::try_from(start).map_err(io::Error::other)?;
            wire.count = u32::try_from(count).map_err(io::Error::other)?;
            Operation::ReviewLines
        }
        Command::ContextAddFragment { index } => {
            wire.tab = u64::try_from(index).map_err(io::Error::other)?;
            Operation::ReviewFragment
        }
        Command::ImportLocal { path, kind, sha256 } => {
            wire.receipt = checked_file(root, &path, &sha256, browser::MAX_IMPORT)?;
            wire.relative_path = path;
            wire.render_kind = kind;
            wire.sha256 = sha256;
            Operation::ImportLocal
        }
        Command::ReloadLocal { path, kind, sha256 } => {
            wire.receipt = checked_file(root, &path, &sha256, browser::MAX_IMPORT)?;
            wire.relative_path = path;
            wire.render_kind = kind;
            wire.sha256 = sha256;
            Operation::ReloadLocal
        }
        Command::ImportPage { path, sha256 } => {
            receipt(root, &mut wire, &path, sha256)?;
            Operation::ImportPage
        }
        Command::ImportSearch { path, sha256 } => {
            receipt(root, &mut wire, &path, sha256)?;
            Operation::ImportSearch
        }
        Command::ReloadPage { path, sha256 } => {
            receipt(root, &mut wire, &path, sha256)?;
            Operation::ReloadPage
        }
        Command::ReloadSearch { path, sha256 } => {
            receipt(root, &mut wire, &path, sha256)?;
            Operation::ReloadSearch
        }
        Command::OpenResult {
            index,
            path,
            sha256,
        } => {
            wire.tab = u64::try_from(index).map_err(io::Error::other)?;
            receipt(root, &mut wire, &path, sha256)?;
            Operation::OpenResult
        }
        _ => return Err(failure("operation not enabled in owned daemon")),
    };
    wire.operation = op as i32;
    Ok(wire)
}
fn receipt(root: &Path, wire: &mut Wire, path: &str, hash: String) -> io::Result<()> {
    wire.receipt = checked_file(root, path, &hash, browser::MAX_IMPORT)?;
    wire.sha256 = hash;
    Ok(())
}
pub(crate) fn owned_session(
    root_arg: &OsStr,
    exe: &OsStr,
    hash: &OsStr,
    helper: Option<(&OsStr, &OsStr)>,
    mut input: impl BufRead,
    mut output: impl Write,
) -> io::Result<()> {
    let root = root(Path::new(root_arg))?;
    let mut owned = Owned::launch(exe, hash, helper)?;
    let mut line = Vec::new();
    for seq in 1..=MAX_REQUESTS {
        line.clear();
        let size = (&mut input)
            .take(MAX_COMMAND as u64 + 1)
            .read_until(b'\n', &mut line)?;
        if size == 0 {
            break;
        }
        if size > MAX_COMMAND {
            return Err(failure("owned command exceeds limit"));
        }
        let result = match serde_json::from_slice::<Request>(&line) {
            Ok(request) if request.revision == owned.revision => {
                match request.command {
                    Command::AccessState {} | Command::DisableRemote {} => Some(
                        json!({"schema":1,"type":"browser_session_access","remote":"denied","loopback":"denied","context":if owned.confirmation_enabled {"ask_local_only"} else {"denied"},"site_permissions":"denied","provider_export":false}),
                    ),
                    cmd => match self::request(&root, cmd) {
                        Ok(wire)
                            if browser::validate_request(&owned.prepare(wire.clone())).is_ok()
                                && (owned.confirmation_enabled
                                    || !matches!(
                                        Operation::try_from(wire.operation),
                                        Ok(Operation::ReviewLines | Operation::ReviewFragment)
                                    )) =>
                        {
                            // Transport failures terminate this bridge; never
                            // retry a mutation after an uncertain reply.
                            let disable = wire.operation == Operation::DisableContext as i32;
                            let reply = owned.call(wire)?;
                            if reply.code == Code::Ok as i32 {
                                let data = serde_json::from_slice::<Value>(&reply.data)?;
                                if disable {
                                    if data["context"] != "denied" {
                                        return Err(failure("context revocation unconfirmed"));
                                    }
                                    owned.confirmation_enabled = false;
                                }
                                Some(data)
                            } else {
                                None
                            }
                        }
                        _ => None,
                    },
                }
            }
            _ => None,
        };
        let value = match result {
            Some(data) => {
                json!({"schema":1,"seq":seq,"ok":true,"revision":owned.revision,"result":data})
            }
            None => {
                json!({"schema":1,"seq":seq,"ok":false,"revision":owned.revision,"error":"request_rejected"})
            }
        };
        serde_json::to_writer(&mut output, &value)?;
        writeln!(output)?;
        output.flush()?;
    }
    // Request explicit detach on ordinary EOF. An uncertain reply never
    // permits reuse of this child or its state.
    let reply = owned.call(Wire {
        operation: Operation::Close as i32,
        ..Default::default()
    })?;
    if reply.code != Code::Ok as i32 {
        return Err(failure("daemon detach rejected"));
    }
    owned.input.take();
    if !owned.child.wait()?.success() {
        return Err(failure("daemon exit not confirmed"));
    }
    Ok(())
}
