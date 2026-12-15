//! Read-only client for an already running authenticated Claude host.
//! No daemon startup, account selection, login, or direct provider commands.
//! Stop intents remain subject to independent native-owner confirmation.
use ai_ipc::{claude_runtime as wire, control::ControlError, linux};
use std::{
    ffi::OsString,
    path::Path,
    time::{Duration, Instant},
};
pub(super) const HELP: &str = "  ai-daemon lab-claude-status <dir> <session> <account>\n  ai-daemon lab-claude-catalog <dir> <session> <account> [--after <account>]\n  ai-daemon lab-claude-observation <dir> <session> <account>\n  ai-daemon lab-claude-propose-stop <dir> <session> <account> <revision>\n  ai-daemon lab-claude-withdraw-stop <dir> <session> <account> <revision>\n  Runtime commands optionally accept final --conversation <chat> (strict local binding; not catalog)\n";
fn value(v: &OsString) -> Result<String, ControlError> {
    v.to_str().map(str::to_owned).ok_or(ControlError::Invalid)
}
fn live(anchor: Instant, observed: u64, expires: u64) -> Result<(), ControlError> {
    let ttl = expires
        .checked_sub(observed)
        .filter(|x| *x > 0 && *x <= 15_000)
        .ok_or(ControlError::Invalid)?;
    if anchor.elapsed() >= Duration::from_millis(ttl) {
        return Err(ControlError::Timeout);
    }
    Ok(())
}
pub(super) async fn run(args: &[OsString]) -> Result<bool, ControlError> {
    let Some(cmd) = args.first().and_then(|v| v.to_str()) else {
        return Ok(false);
    };
    if !matches!(cmd, "lab-claude-status" | "lab-claude-catalog" | "lab-claude-observation" | "lab-claude-propose-stop" | "lab-claude-withdraw-stop") {
        return Ok(false);
    }
    let [_, dir, session, account, rest @ ..] = args else {
        return Err(ControlError::Invalid);
    };
    let dir = Path::new(dir);
    if !dir.is_absolute() {
        return Err(ControlError::Path);
    }
    let session = value(session)?;
    let account = value(account)?;
    // Optional strict conversation fence for the existing runtime commands.
    // Catalog remains metadata-only and never accepts a chat selector.
    let (rest,conversation)=match rest{
        [prefix @ ..,flag,id] if flag=="--conversation"&&cmd!="lab-claude-catalog"=>{
            let chat=value(id)?;
            ai_domain::ConversationId::parse(&chat).map_err(|_|ControlError::Invalid)?;
            (prefix,chat)
        }
        _=>(rest,String::new()),
    };
    if cmd != "lab-claude-catalog" {
        let requested_revision = match (cmd, rest) {
            ("lab-claude-status" | "lab-claude-observation", []) => None,
            ("lab-claude-propose-stop" | "lab-claude-withdraw-stop", [revision]) => Some(value(revision)?.parse::<u64>().map_err(|_| ControlError::Invalid)?),
            _ => return Err(ControlError::Invalid),
        };
        let q = wire::Request {
            version: wire::VERSION,
            sequence: 1,
            session,
            account,
            epoch: 1,
            operation: wire::Operation::Status as i32,
            revision: 0,
            conversation,
        };
        let anchor = Instant::now();
        let r = linux::claude_runtime_request(dir, q.clone()).await?;
        if r.code != wire::Code::Ok as i32 {
            return Err(ControlError::Unavailable);
        }
        live(anchor, r.observed_ms, r.expires_ms)?;
        if cmd != "lab-claude-status" {
            let operation = match cmd {
                "lab-claude-observation" if r.observation_available => wire::Operation::ReadObservation,
                "lab-claude-propose-stop" if r.can_stop && requested_revision == Some(r.revision) => wire::Operation::ProposeStop,
                "lab-claude-withdraw-stop" if r.stop_pending && requested_revision == Some(r.revision) => wire::Operation::WithdrawStop,
                _ => return Err(ControlError::Unavailable),
            };
            let request = wire::Request { sequence: 2, operation: operation as i32, revision: r.revision,
                conversation:r.conversation.clone(), ..q };
            let ttl = Duration::from_millis(r.expires_ms - r.observed_ms).checked_sub(anchor.elapsed()).filter(|t| !t.is_zero()).ok_or(ControlError::Timeout)?;
            let reply = tokio::time::timeout(ttl, linux::claude_runtime_request(dir, request)).await.map_err(|_| ControlError::Timeout)??;
            if reply.code != wire::Code::Ok as i32 || reply.conversation!=r.conversation {
                return Err(ControlError::Unavailable);
            }
            live(anchor, r.observed_ms, r.expires_ms)?;
            live(anchor, reply.observed_ms, reply.expires_ms)?;
            if operation == wire::Operation::ReadObservation {
                let observation = reply.observation.ok_or(ControlError::Invalid)?;
                println!("session={} account={} epoch={} observation={observation:?}", reply.session, reply.account, reply.epoch);
            } else {
                println!("session={} account={} epoch={} revision={} stop_pending={} native_effect_confirmed=false", reply.session, reply.account, reply.epoch, reply.revision, reply.stop_pending);
            }
            return Ok(true);
        }
        let stage = wire::Stage::try_from(r.stage).map_err(|_| ControlError::Invalid)?;
        println!(
            "session={} account={} epoch={} conversation={} stage={stage:?} revision={} stopping={} recovery_required={} observation_available={}",
            r.session,
            r.account,
            r.epoch,
            if r.conversation.is_empty(){"unverified"}else{r.conversation.as_str()},
            r.revision,
            r.stopping,
            r.recovery_required,
            r.observation_available
        );
    } else {
        let after = match rest {
            [] => None,
            [flag, id] if flag == "--after" => Some(value(id)?),
            _ => return Err(ControlError::Invalid),
        };
        let q = wire::CatalogRequest {
            version: wire::VERSION,
            sequence: 1,
            session,
            account,
            epoch: 1,
            after,
            limit: wire::CATALOG_LIMIT,
        };
        let anchor = Instant::now();
        let r = linux::claude_catalog_request(dir, q).await?;
        if r.code != wire::Code::Ok as i32 {
            return Err(ControlError::Unavailable);
        }
        live(anchor, r.observed_ms, r.expires_ms)?;
        for row in r.accounts {
            println!(
                "account={} epoch={} subscription={} revoked={} authorization=unverified",
                row.account, row.epoch, row.subscription, row.revoked
            );
        }
        if let Some(next) = r.next {
            println!("next={next}");
        }
    }
    Ok(true)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn deadline_is_conservative() {
        assert!(live(Instant::now(), 10, 10).is_err());
        assert!(live(Instant::now(), 10, 15_011).is_err());
        assert!(live(Instant::now(), 10, 15_010).is_ok());
    }
}
