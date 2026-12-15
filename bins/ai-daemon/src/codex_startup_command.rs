//! Explicit operator-only provision/reopen of the real Linux store.
//! Inventory starts the broker suspended and may advance its startup epoch.
//! It never enables inference, opens OAuth, reads credentials or creates
//! missing stores on reopen. A recovery-required result is not auto-repaired.
use ai_daemon::codex_runtime::{Mode, Opened, Runtime};
#[cfg(target_os="linux")]
use ai_domain::OwnerId;
#[cfg(target_os="linux")]
use ai_persistence::Instance;
use ai_provider_gateway::{credential_broker::host::SystemClock, lifecycle::Limits};
use std::{ffi::OsString, io, path::Path};

fn invalid() -> io::Error { io::Error::new(io::ErrorKind::InvalidInput, "invalid Codex store arguments") }
fn failure(error: impl std::fmt::Debug) -> io::Error {
    // All runtime errors intentionally contain enums, never profile text,
    // paths, URLs or secrets. Do not render nested SQL/IO diagnostics.
    let _ = error;
    io::Error::other("Codex startup refused; verify schema, identity, independent witness and recovery state")
}
fn install_id(raw: &str) -> Result<[u8;32], io::Error> {
    if raw.len() != 64 || !raw.bytes().all(|c| c.is_ascii_hexdigit()) { return Err(invalid()); }
    let mut result = [0;32];
    for (i, byte) in result.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&raw[i*2..i*2+2],16).map_err(|_| invalid())?;
    }
    if result == [0;32] { return Err(invalid()); }
    Ok(result)
}
#[cfg(all(target_os="linux",feature="linux-codex-store"))]
pub async fn run(args: &[OsString]) -> Result<bool, Box<dyn std::error::Error>> {
    let [cmd, dir, owner, installation, witness, credentials, confirm] = args else { return Ok(false); };
    let mode = if cmd == "lab-codex-store-init" { Mode::ProvisionConfirmed }
        else if cmd == "lab-codex-store-inventory" { Mode::Reopen }
        else { return Ok(false); };
    if confirm != "--confirm-independent-store" { return Err(invalid().into()); }
    let owner = OwnerId::parse(owner.to_str().ok_or_else(invalid)?).map_err(|_| invalid())?;
    let installation = install_id(installation.to_str().ok_or_else(invalid)?)?;
    let witness = witness.to_str().ok_or_else(invalid)?;
    let credentials = credentials.to_str().ok_or_else(invalid)?;
    let db = Instance::open(Path::new(dir)).await?;
    let clock = SystemClock;
    let limits = Limits { workers: 1, startup_ms: 30_000, run_ms: 600_000, idle_ms: 30_000, stop_ms: 10_000 };
    let opened=Runtime::open_linux(db, owner, installation, witness, credentials, true, mode, limits, &clock)
        .await.map_err(failure)?;
    inventory(opened,&clock).await
}
#[cfg(all(windows,feature="windows-codex-store"))]
pub async fn run(args:&[OsString])->Result<bool,Box<dyn std::error::Error>>{
    use ai_provider_gateway::lifecycle::process::windows_identity::Principal;
    let [cmd,dir,sid,installation,system_root,powershell,confirm]=args else{return Ok(false);};
    let mode=if cmd=="lab-codex-windows-init"{Mode::ProvisionConfirmed}
        else if cmd=="lab-codex-windows-inventory"{Mode::Reopen}
        else{return Ok(false);};
    if confirm!="--confirm-independent-store"{return Err(invalid().into());}
    let installation=install_id(installation.to_str().ok_or_else(invalid)?)?;
    let digest=install_id(powershell.to_str().ok_or_else(invalid)?)?;
    // The operator independently pins the installed PowerShell artifact
    // and expected SID; readback from Windows must match the pin.
    let system_root=std::fs::canonicalize(Path::new(system_root))?;
    let root=std::fs::canonicalize(Path::new(dir))?;
    let principal=Principal::open(&system_root,digest,sid.to_str().ok_or_else(invalid)?).map_err(failure)?;
    let clock=SystemClock;
    let limits=Limits{workers:1,startup_ms:30_000,run_ms:600_000,idle_ms:30_000,stop_ms:10_000};
    let opened=Runtime::open_windows(&root,principal,installation,true,mode,limits,&clock).await.map_err(failure)?;
    inventory(opened,&clock).await
}
async fn inventory<B:ai_provider_gateway::credential_vault::OsStore>(opened:Opened<B>,clock:&SystemClock)
    ->Result<bool,Box<dyn std::error::Error>>{
    match opened {
        Opened::BrokerRecovery { session, db } => {
            drop(session); db.close().await;
            return Err(io::Error::other("Credential Broker recovery required; no dispatch").into());
        }
        Opened::Suspended(mut runtime) => {
            let result = async {
                let mut after = None;
                for _ in 0..=16 {
                    let page = runtime.account_page(after.as_ref(), 16).await.map_err(failure)?;
                    println!("broker_available={} dispatch_held={}", page.broker_available, page.dispatch_held);
                    for entry in &page.entries {
                        println!("account={} generation={} state={:?} held={} revoked={} selectable={}",
                            entry.account.as_str(), entry.generation, entry.status, entry.held,
                            entry.centrally_revoked, entry.selectable);
                    }
                    match page.next_after {
                        Some(next) => after = Some(next),
                        None => return Ok::<(), io::Error>(()),
                    }
                }
                Err(io::Error::other("account inventory bound exceeded"))
            }.await;
            let closed = runtime.shutdown(clock).await.map_err(failure);
            result?; closed?;
            println!("Codex store suspended; no provider dispatch");
        }
    }
    Ok(true)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn installation_is_exact_nonzero_hex() {
        assert!(install_id(&"00".repeat(32)).is_err());
        assert!(install_id(&"é".repeat(32)).is_err());
        assert_eq!(install_id(&"ab".repeat(32)).ok(), Some([0xab;32]));
    }
}
