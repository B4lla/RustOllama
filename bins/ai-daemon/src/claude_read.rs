//! Read-only client for an already running authenticated Claude host.
//! No daemon startup, account selection, login, or provider commands.
use ai_ipc::{claude_runtime as wire, control::ControlError, linux};
use std::{
    ffi::OsString,
    path::Path,
    time::{Duration, Instant},
};
pub(super) const HELP: &str = "  ai-daemon lab-claude-status <dir> <session> <account>\n  ai-daemon lab-claude-catalog <dir> <session> <account> [--after <account>]\n";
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
    if !matches!(cmd, "lab-claude-status" | "lab-claude-catalog") {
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
    if cmd == "lab-claude-status" {
        if !rest.is_empty() {
            return Err(ControlError::Invalid);
        }
        let q = wire::Request {
            version: wire::VERSION,
            sequence: 1,
            session,
            account,
            epoch: 1,
            operation: wire::Operation::Status as i32,
            revision: 0,
        };
        let anchor = Instant::now();
        let r = linux::claude_runtime_request(dir, q).await?;
        if r.code != wire::Code::Ok as i32 {
            return Err(ControlError::Unavailable);
        }
        live(anchor, r.observed_ms, r.expires_ms)?;
        let stage = wire::Stage::try_from(r.stage).map_err(|_| ControlError::Invalid)?;
        println!(
            "session={} account={} epoch={} stage={stage:?} revision={} stopping={} recovery_required={} observation_available={}",
            r.session,
            r.account,
            r.epoch,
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
