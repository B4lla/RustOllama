//! Explicit standalone offline browser RPC laboratory.
//! No inference or human approval is invoked by this command.
use crate::stop_signals::StopSignals;
use ai_context_engine::{Binding, Budget};
use ai_daemon::browser_rpc::BrowserRpc;
use ai_ipc::{control::ControlError, linux};
use ai_persistence::Instance;
use std::{
    ffi::OsString,
    io,
    path::Path,
    time::{Duration, Instant},
};

fn digest(raw: &OsString) -> io::Result<[u8; 32]> {
    let s = raw
        .to_str()
        .ok_or_else(|| io::Error::other("invalid binding digest"))?;
    if s.len() != 64
        || !s
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(io::Error::other("invalid binding digest"));
    }
    let mut result = [0; 32];
    for (i, byte) in result.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16)
            .map_err(|_| io::Error::other("invalid binding digest"))?;
    }
    if result == [0; 32] {
        return Err(io::Error::other("zero binding digest"));
    }
    Ok(result)
}
pub(super) async fn run(args: &[OsString]) -> Result<bool, Box<dyn std::error::Error>> {
    if args.first().is_some_and(|cmd| cmd == "lab-browser-request") {
        return client(args).await;
    }
    let [cmd, dir, model, tokenizer, template] = args else {
        return Ok(false);
    };
    if cmd != "lab-serve-browser" {
        return Ok(false);
    }
    let binding = Binding {
        model: digest(model)?,
        tokenizer: digest(tokenizer)?,
        template_and_tools: digest(template)?,
    };
    let mut signals = StopSignals::register()?;
    let dir = linux::checked_directory(Path::new(dir))?;
    let db = Instance::open(&dir).await?;
    let result = async {
        let listener = linux::Listener::bind_browser(&dir)?;
        let mut rpc = BrowserRpc::new(
            binding,
            Budget {
                window: 4096,
                output_reserve: 512,
                margin: 128,
            },
        );
        let clock = Instant::now();
        let now = || u64::try_from(clock.elapsed().as_millis()).unwrap_or(u64::MAX);
        println!("browser_ipc=ready mode=offline model_invoked=false");
        loop {
            let accepted = tokio::select! {
                biased;
                _=signals.wait()=>break,
                _=tokio::time::sleep(Duration::from_secs(30))=>{
                    rpc.host_mut().expire_idle(now()).map_err(ControlError::Io)?;
                    continue;
                },
                result=listener.accept()=>result,
            };
            match accepted {
                Ok(peer) => {
                    // Once admitted, finish this bounded request before stopping;
                    // a signal cannot silently interrupt a mutation.
                    let _ = linux::browser_session(peer, |uid, request| {
                        rpc.dispatch(&db, uid, request, now())
                    })
                    .await;
                }
                Err(ControlError::Identity) => continue,
                Err(error) => return Err(error),
            }
        }
        Ok::<(), ControlError>(())
    }
    .await;
    db.close().await;
    result?;
    Ok(true)
}

// One-shot client. The daemon owns all state. No file path is sent to it;
// a reviewed local receipt is read once by this operator's client.
async fn client(args: &[OsString]) -> Result<bool, Box<dyn std::error::Error>> {
    use ai_ipc::browser::{self, Code, Operation, Request};
    use std::{fs, io::Read};
    fn invalid() -> io::Error {
        io::Error::other("invalid browser client arguments")
    }
    fn text(raw: &OsString) -> io::Result<&str> {
        raw.to_str().ok_or_else(invalid)
    }
    fn number<T: std::str::FromStr>(raw: &OsString) -> io::Result<T> {
        text(raw)?.parse().map_err(|_| invalid())
    }
    let [_, dir, rest @ ..] = args else {
        return Ok(false);
    };
    let mut request = Request {
        version: browser::VERSION,
        ..Default::default()
    };
    match rest {
        [op, session] if op == "attach" => {
            request.operation = Operation::Attach as i32;
            request.sequence = 1;
            request.session = text(session)?.to_owned();
        }
        [handle, sequence, revision, op, extra @ ..] => {
            request.handle = number(handle)?;
            request.sequence = number(sequence)?;
            request.revision = number(revision)?;
            let operation = match (text(op)?, extra) {
                ("tabs", []) => Operation::Tabs,
                ("open-tab", []) => Operation::OpenTab,
                ("back", []) => Operation::Back,
                ("forward", []) => Operation::Forward,
                ("close", []) => Operation::Close,
                ("context", []) => Operation::ContextInventory,
                ("context-remove", [snapshot, ids @ ..]) => {
                    request.context_snapshot = text(snapshot)?.to_owned();
                    request.context_ids = ids
                        .iter()
                        .map(|id| text(id).map(str::to_owned))
                        .collect::<io::Result<Vec<_>>>()?;
                    Operation::RemoveContext
                }
                ("context-clear", [snapshot]) => {
                    request.context_snapshot = text(snapshot)?.to_owned();
                    Operation::ClearContext
                }
                ("select-tab", [id]) => {
                    request.tab = number(id)?;
                    Operation::SelectTab
                }
                ("close-tab", [id]) => {
                    request.tab = number(id)?;
                    Operation::CloseTab
                }
                ("select-result", [index]) => {
                    request.tab = number(index)?;
                    Operation::SelectResult
                }
                ("page", [start, count]) => {
                    request.start = number(start)?;
                    request.count = number(count)?;
                    Operation::Page
                }
                ("excerpt", [start, count]) => {
                    request.start = number(start)?;
                    request.count = number(count)?;
                    Operation::Excerpt
                }
                ("find", [query]) => {
                    request.query = text(query)?.to_owned();
                    Operation::Find
                }
                ("import-page", [path, sha])
                | ("import-search", [path, sha])
                | ("reload-page", [path, sha])
                | ("reload-search", [path, sha]) => {
                    request.receipt = read_receipt(path)?;
                    request.sha256 = text(sha)?.to_owned();
                    match text(op)? {
                        "import-page" => Operation::ImportPage,
                        "import-search" => Operation::ImportSearch,
                        "reload-page" => Operation::ReloadPage,
                        _ => Operation::ReloadSearch,
                    }
                }
                ("open-result", [index, path, sha]) => {
                    request.tab = number(index)?;
                    request.receipt = read_receipt(path)?;
                    request.sha256 = text(sha)?.to_owned();
                    Operation::OpenResult
                }
                _ => return Err(invalid().into()),
            };
            request.operation = operation as i32;
        }
        _ => return Err(invalid().into()),
    }
    let reply = linux::browser_request(Path::new(dir), request).await?;
    if reply.code != Code::Ok as i32 {
        return Err(io::Error::other(
            "browser request unavailable; use a higher sequence and tabs to resynchronize",
        )
        .into());
    }
    let data: serde_json::Value = serde_json::from_slice(&reply.data)?;
    println!(
        "{}",
        serde_json::to_string(&serde_json::json!({
            "version":reply.version,"sequence":reply.sequence,"handle":reply.handle,
            "revision":reply.revision,"data":data
        }))?
    );
    return Ok(true);

    fn read_receipt(path: &OsString) -> io::Result<Vec<u8>> {
        let path = Path::new(path);
        if !fs::symlink_metadata(path)?.is_file() {
            return Err(invalid());
        }
        let file = fs::File::open(path)?;
        if !file.metadata()?.is_file() || file.metadata()?.len() > browser::MAX_IMPORT as u64 {
            return Err(invalid());
        }
        let mut bytes = Vec::new();
        file.take(browser::MAX_IMPORT as u64 + 1)
            .read_to_end(&mut bytes)?;
        if bytes.is_empty() || bytes.len() > browser::MAX_IMPORT {
            return Err(invalid());
        }
        Ok(bytes)
    }
}
