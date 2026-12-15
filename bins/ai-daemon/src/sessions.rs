//! Offline logical session commands; no process starts or stops here.
use crate::{now_ms, parse_id};
use ai_domain::{Conversation, Run, Session, SessionId};
use ai_persistence::{Instance, StoreError, TokenObservation};
use std::{ffi::OsString, path::Path};

pub(super) async fn run(args: &[OsString]) -> Result<bool, Box<dyn std::error::Error>> {
    let [cmd, dir, rest @ ..] = args else { return Ok(false); };
    let Some(command) = cmd.to_str() else { return Ok(false); };
    if !matches!((command, rest), ("lab-create-session", [_, _]) | ("lab-close-session", [_]) | ("lab-list-sessions", [] | [_]) | ("lab-run-session", [_])
        | ("lab-provider-session", [_]) | ("lab-provider-turn", [_]) | ("lab-provider-usage", [_, _] | [_, _, _]) | ("lab-list-provider-sessions", [] | [_])) {
        return Ok(false);
    }
    let dir = ai_ipc::linux::checked_directory(Path::new(dir))?;
    let uid = ai_ipc::linux::local_uid()?;
    let mut db = Instance::open(&dir).await?;
    let result = async {
        match (command, rest) {
            ("lab-create-session", [session, chat]) => {
                db.create_session(uid, &parse_id::<Session>(session)?, &parse_id::<Conversation>(chat)?, now_ms()?).await?;
                println!("state=open logical_only=true");
            }
            ("lab-close-session", [session]) => {
                db.close_session(uid, &parse_id::<Session>(session)?, now_ms()?).await?;
                println!("state=closed logical_only=true");
            }
            ("lab-list-sessions", [] | [_]) => {
                let after: Option<SessionId> = rest.first().map(parse_id).transpose()?;
                for session in db.list_sessions(uid, after.as_ref(), 16).await? {
                    println!("session={} chat={} created_ms={} closed_ms={} logical_only=true", session.id.as_str(), session.conversation.as_str(), session.created_ms,
                        session.closed_ms.map_or_else(|| "none".to_owned(), |v| v.to_string()));
                }
            }
            ("lab-provider-session", [session]) => {
                let id = parse_id::<Session>(session)?;
                let record = db.inspect_provider_session(uid, &id, now_ms()?).await?;
                if let Some(record) = record {
                    print_provider_session(&record);
                } else {
                    println!("binding=none");
                }
            }
            ("lab-provider-turn", [run]) => {
                let id = parse_id::<Run>(run)?;
                if let Some(record) = db.inspect_provider_turn(uid, &id, now_ms()?).await? {
                    println!("run={} session={} provider={} session_state={} capability_revision={} metadata_only=true",
                        record.run.as_str(), record.session.session.as_str(),
                        record.session.provider.as_str(), record.session.state.as_str(),
                        record.capability_revision.map_or_else(|| "unknown".into(), |r| r.to_string()));
                } else {
                    println!("binding=none");
                }
            }
            ("lab-provider-usage", [session, run] | [session, run, _]) => {
                let session = parse_id::<Session>(session)?;
                let run = parse_id::<Run>(run)?;
                let after = match rest.get(2) {
                    Some(raw) => raw.to_str().and_then(|v| v.parse::<u64>().ok())
                        .ok_or(StoreError::ProviderTransition)?,
                    None => 0,
                };
                let page = db.list_provider_usage(uid, &session, &run, after, 16).await?;
                for record in page.records {
                    let (kind, value) = match record.observation {
                        TokenObservation::Unknown => ("unknown", "none".to_owned()),
                        TokenObservation::Estimated(n) => ("estimated", n.to_string()),
                        TokenObservation::Measured(n) => ("measured", n.to_string()),
                    };
                    println!("sequence={} metric={} observation={} value={} recorded_ms={} metadata_only=true",
                        record.sequence, record.metric.as_str(), kind, value, record.recorded_ms);
                }
                if let Some(next) = page.next {
                    println!("next={next}");
                }
            }
            ("lab-list-provider-sessions", [] | [_]) => {
                let after: Option<SessionId> = rest.first().map(parse_id).transpose()?;
                let page = db.list_saved_provider_sessions(uid, after.as_ref(), 16, now_ms()?).await?;
                for record in page.records {
                    print_provider_session(&record);
                }
                if let Some(next) = page.next {
                    println!("next={}", next.as_str());
                }
            }
            ("lab-run-session", [run]) => {
                if let Some(row) = db.run_session(uid, &parse_id::<Run>(run)?).await? {
                    if let Some(project) = row.project {
                        println!("session={} chat={} workspace={} project={} logical_only=true", row.session.as_str(), row.conversation.as_str(), project.workspace.as_str(), project.project.as_str());
                    } else {
                        println!("session={} chat={} project=none logical_only=true", row.session.as_str(), row.conversation.as_str());
                    }
                } else { println!("reference=none"); }
            }
            _ => return Err(StoreError::SessionUnavailable),
        }
        Ok::<(), StoreError>(())
    }.await;
    db.close().await;
    result?;
    Ok(true)
}

fn print_provider_session(record: &ai_persistence::SavedProviderSession) {
    println!("session={} provider={} state={} metadata_only=true",
        record.session.as_str(), record.provider.as_str(), record.state.as_str());
}
