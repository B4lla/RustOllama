//! Offline logical session commands; no process starts or stops here.
use crate::{now_ms, parse_id};
use ai_domain::{Conversation, Session, SessionId};
use ai_persistence::{Instance, StoreError};
use std::{ffi::OsString, path::Path};

pub(super) async fn run(args: &[OsString]) -> Result<bool, Box<dyn std::error::Error>> {
    let [cmd, dir, rest @ ..] = args else { return Ok(false); };
    let Some(command) = cmd.to_str() else { return Ok(false); };
    if !matches!((command, rest), ("lab-create-session", [_, _]) | ("lab-close-session", [_]) | ("lab-list-sessions", [] | [_])) {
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
            _ => return Err(StoreError::SessionUnavailable),
        }
        Ok::<(), StoreError>(())
    }.await;
    db.close().await;
    result?;
    Ok(true)
}
