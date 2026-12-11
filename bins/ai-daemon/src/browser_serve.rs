//! Explicit standalone offline browser RPC laboratory.
//! No inference or human approval is invoked by this command.
use crate::stop_signals::StopSignals;
use ai_context_engine::{Binding,Budget};
use ai_daemon::browser_rpc::BrowserRpc;
use ai_ipc::{control::ControlError,linux};
use ai_persistence::Instance;
use std::{ffi::OsString,path::Path,time::{Duration,Instant},io};

fn digest(raw: &OsString) -> io::Result<[u8;32]> {
    let s = raw.to_str().ok_or_else(|| io::Error::other("invalid binding digest"))?;
    if s.len()!=64 || !s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
        return Err(io::Error::other("invalid binding digest"));
    }
    let mut result = [0;32];
    for (i,byte) in result.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&s[i*2..i*2+2],16).map_err(|_| io::Error::other("invalid binding digest"))?;
    }
    if result == [0;32] { return Err(io::Error::other("zero binding digest")); }
    Ok(result)
}
pub(super) async fn run(args: &[OsString]) -> Result<bool, Box<dyn std::error::Error>> {
    let [cmd,dir,model,tokenizer,template] = args else { return Ok(false); };
    if cmd != "lab-serve-browser" { return Ok(false); }
    let binding = Binding {model:digest(model)?,tokenizer:digest(tokenizer)?,template_and_tools:digest(template)?};
    let mut signals = StopSignals::register()?;
    let dir = linux::checked_directory(Path::new(dir))?;
    let db = Instance::open(&dir).await?;
    let result = async {
        let listener = linux::Listener::bind_browser(&dir)?;
        let mut rpc = BrowserRpc::new(binding,Budget {window:4096,output_reserve:512,margin:128});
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
                    let _ = linux::browser_session(peer,|uid,request| rpc.dispatch(&db,uid,request,now())).await;
                }
                Err(ControlError::Identity) => continue,
                Err(error) => return Err(error),
            }
        }
        Ok::<(),ControlError>(())
    }.await;
    db.close().await;
    result?;
    Ok(true)
}
