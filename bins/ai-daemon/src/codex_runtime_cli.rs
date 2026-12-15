//! Explicit client for an existing Codex runtime owner. Never starts a
//! worker, authorizes a native write, or falls back to another account.
use ai_ipc::{control::ControlError, linux, provider_runtime as wire};
use std::{
    ffi::OsString,
    path::Path,
    time::{Duration, Instant},
};

pub(super) const HELP: &str = "\nCodex runtime (existing authenticated Linux host):\n  ai-daemon lab-codex-runtime <dir> <session> <run> <account> <epoch> status|usage\n  ai-daemon lab-codex-runtime <dir> <session> <run> <account> <epoch> response <index>\n  ai-daemon lab-codex-runtime <dir> <session> <run> <account> <epoch> propose <revision> refresh|interrupt|compact\n  ai-daemon lab-codex-runtime <dir> <session> <run> <account> <epoch> propose <revision> send <message-id> <message-sequence>\n  ai-daemon lab-codex-runtime <dir> <session> <run> <account> <epoch> withdraw <revision> refresh|interrupt|compact|send\n  Proposals require independent native-owner confirmation; never replay an uncertain request.\n";

fn value(v: &OsString) -> Result<&str, ControlError> {
    v.to_str().ok_or(ControlError::Invalid)
}
fn number<T: std::str::FromStr>(v: &OsString) -> Result<T, ControlError> {
    value(v)?.parse().map_err(|_| ControlError::Invalid)
}
fn action(v: &OsString) -> Result<wire::Action, ControlError> {
    match value(v)? {
        "refresh" => Ok(wire::Action::RefreshQuota),
        "interrupt" => Ok(wire::Action::Interrupt),
        "compact" => Ok(wire::Action::Compact),
        "send" => Ok(wire::Action::SendSavedText),
        _ => Err(ControlError::Invalid),
    }
}
fn remaining(anchor: Instant, r: &wire::Reply) -> Result<Duration, ControlError> {
    let ttl = r.expires_ms.checked_sub(r.observed_ms)
        .filter(|t| *t > 0 && *t <= 15_000)
        .ok_or(ControlError::Invalid)?;
    Duration::from_millis(ttl).checked_sub(anchor.elapsed())
        .filter(|t| !t.is_zero()).ok_or(ControlError::Timeout)
}
fn target(r: &wire::Reply, account: &str, epoch: u64) -> Result<(), ControlError> {
    if r.code != wire::Code::Ok as i32 {
        return Err(ControlError::Unavailable);
    }
    if r.account != account || r.account_epoch != epoch {
        return Err(ControlError::Identity);
    }
    Ok(())
}
fn intent(
    status: &wire::Reply,
    revision: u64,
    op: wire::Operation,
    action: wire::Action,
    message: Option<(&str, u64)>,
) -> Result<wire::Request, ControlError> {
    if revision != status.revision
        || match op {
            wire::Operation::Propose => status.pending != 0 || !status.allowed.contains(&(action as i32)),
            wire::Operation::Withdraw => status.pending != action as i32,
            _ => true,
        }
    {
        return Err(ControlError::Invalid);
    }
    let (message_id, message_sequence) = message.unwrap_or(("", 0));
    let request = wire::Request {
        version: wire::VERSION,
        sequence: 2,
        operation: op as i32,
        session: status.session.clone(),
        run: status.run.clone(),
        revision,
        action: action as i32,
        message_id: message_id.to_owned(),
        message_sequence,
        ..Default::default()
    };
    wire::validate_request(&request)?;
    Ok(request)
}
pub(super) async fn run(args: &[OsString]) -> Result<bool, ControlError> {
    if args.first().and_then(|v| v.to_str()) != Some("lab-codex-runtime") {
        return Ok(false);
    }
    let [_, dir, session, run, account, epoch, operation, rest @ ..] = args else {
        return Err(ControlError::Invalid);
    };
    let dir = Path::new(dir);
    if !dir.is_absolute() {
        return Err(ControlError::Path);
    }
    let account = value(account)?;
    ai_domain::JobId::parse(account).map_err(|_| ControlError::Invalid)?;
    let epoch: u64 = number(epoch)?;
    if epoch == 0 {
        return Err(ControlError::Invalid);
    }
    let anchor = Instant::now();
    let status = linux::provider_runtime_request(dir, wire::Request {
        version: wire::VERSION,
        sequence: 1,
        operation: wire::Operation::Status as i32,
        session: value(session)?.to_owned(),
        run: value(run)?.to_owned(),
        ..Default::default()
    }).await?;
    target(&status, account, epoch)?;
    let ttl = remaining(anchor, &status)?;
    let snapshot = wire::Snapshot::from_status(&status)?;
    let mut sequence = 1;
    match (value(operation)?, rest) {
        ("status", []) => println!(
            "session={} run={} account={} epoch={} phase={:?} revision={} pending={} allowed={:?} snapshot={} responses={} omitted={} windows={} maintenance_run={}",
            status.session, status.run, status.account, status.account_epoch,
            snapshot.phase, status.revision, status.pending, status.allowed,
            status.snapshot, status.message_count, status.omitted_completed,
            status.window_count, status.maintenance_run
        ),
        ("usage", []) => {
            let pages = tokio::time::timeout(ttl, linux::provider_runtime_usage(dir, &snapshot, &mut sequence))
                .await.map_err(|_| ControlError::Timeout)??;
            remaining(anchor, &status)?;
            for page in pages {
                // Prost's debug formatting escapes strings; never print raw terminal control sequences.
                println!("{page:?}");
            }
        }
        ("response", [index]) => {
            let index = number(index)?;
            let item = tokio::time::timeout(ttl, linux::provider_runtime_response(dir, snapshot, index, &mut sequence))
                .await.map_err(|_| ControlError::Timeout)??;
            remaining(anchor, &status)?;
            println!("{}", serde_json::json!({"id":item.id,"complete":item.complete,"text":item.text}));
        }
        (verb @ ("propose" | "withdraw"), [revision, name, extra @ ..]) => {
            let op = if verb == "propose" { wire::Operation::Propose } else { wire::Operation::Withdraw };
            let action = action(name)?;
            let message = match (op, action, extra) {
                (wire::Operation::Propose, wire::Action::SendSavedText, [id, seq]) =>
                    Some((value(id)?, number(seq)?)),
                (wire::Operation::Propose, wire::Action::SendSavedText, _) =>
                    return Err(ControlError::Invalid),
                (_, _, []) => None,
                _ => return Err(ControlError::Invalid),
            };
            let request = intent(&status, number(revision)?, op, action, message)?;
            // The server binds effects to its current revision and run. A
            // lost reply is uncertainty, not permission to submit again.
            let reply = tokio::time::timeout(ttl, linux::provider_runtime_request(dir, request))
                .await.map_err(|_| ControlError::Timeout)??;
            target(&reply, account, epoch)?;
            remaining(anchor, &status)?;
            remaining(anchor, &reply)?;
            println!("session={} run={} account={} epoch={} revision={} pending={} native_effect_confirmed=false",
                reply.session, reply.run, reply.account, reply.account_epoch, reply.revision, reply.pending);
        }
        _ => return Err(ControlError::Invalid),
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_account_and_revision_are_required_before_proposal() {
        let status = wire::Reply {
            code: wire::Code::Ok as i32,
            session: "session-a".into(),
            run: "run-a".into(),
            account: "account-a".into(),
            account_epoch: 1,
            revision: 42,
            allowed: vec![wire::Action::SendSavedText as i32],
            ..Default::default()
        };
        assert!(target(&status, "account-b", 1).is_err());
        assert!(target(&status, "account-a", 2).is_err());
        assert!(target(&status, "account-a", 1).is_ok());
        assert!(intent(&status, 41, wire::Operation::Propose, wire::Action::SendSavedText, Some(("message-a", 1))).is_err());
        assert!(intent(&status, 42, wire::Operation::Propose, wire::Action::SendSavedText, None).is_err());
        assert!(intent(&status, 42, wire::Operation::Propose, wire::Action::SendSavedText, Some(("message-a", 1))).is_ok());
        assert!(intent(&status, 42, wire::Operation::Propose, wire::Action::Interrupt, None).is_err());
    }
    #[test]
    fn expired_or_oversized_snapshot_is_rejected() {
        let mut r = wire::Reply {observed_ms: 10, expires_ms: 10, ..Default::default()};
        assert!(remaining(Instant::now(), &r).is_err());
        r.expires_ms = 15_011;
        assert!(remaining(Instant::now(), &r).is_err());
        r.expires_ms = 15_010;
        assert!(remaining(Instant::now(), &r).is_ok());
    }
}
