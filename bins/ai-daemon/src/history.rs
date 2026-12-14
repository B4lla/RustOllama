//! Explicit offline fixture commands only. No chat IPC or automatic export.
use crate::{now_ms, parse_id, parse_number};
use ai_domain::{ConversationId, MessageId};
use ai_persistence::{Instance, MAX_MESSAGE_BYTES, MessageRole, StoreError};
use std::{
    ffi::OsString,
    io::{self, Read},
    path::Path,
};

fn read_body() -> Result<String, StoreError> {
    let mut bytes = Vec::new();
    io::stdin()
        .lock()
        .take((MAX_MESSAGE_BYTES + 1) as u64)
        .read_to_end(&mut bytes)?;
    if bytes.is_empty() || bytes.len() > MAX_MESSAGE_BYTES {
        return Err(StoreError::InvalidHistory);
    }
    String::from_utf8(bytes).map_err(|_| StoreError::InvalidHistory)
}

pub(super) async fn run(args: &[OsString]) -> Result<bool, Box<dyn std::error::Error>> {
    let [cmd, dir, rest @ ..] = args else {
        return Ok(false);
    };
    let Some(command) = cmd.to_str() else {
        return Ok(false);
    };
    if !matches!(
        command,
        "lab-create-chat"
            | "lab-append-message"
            | "lab-list-chats"
            | "lab-read-messages"
            | "lab-delete-chat"
    ) {
        return Ok(false);
    }
    // Validate shape and read stdin before taking the exclusive DB lease.
    let body = match (command, rest) {
        ("lab-create-chat", [_]) | ("lab-list-chats", [] | [_]) | ("lab-read-messages", [_, _]) => {
            None
        }
        ("lab-delete-chat", [_, confirm]) if confirm == "--confirm" => None,
        ("lab-append-message", [_, _, role]) => {
            MessageRole::parse(role.to_str().ok_or(StoreError::InvalidHistory)?)?;
            Some(read_body()?)
        }
        _ => return Ok(false),
    };
    let dir = ai_ipc::linux::checked_directory(Path::new(dir))?;
    let uid = ai_ipc::linux::local_uid()?;
    let mut db = Instance::open(&dir).await?;
    let result = async {
        match (command, rest) {
            ("lab-create-chat", [chat]) => {
                db.create_conversation(uid, &parse_id::<ai_domain::Conversation>(chat)?, now_ms()?)
                    .await?;
                println!("created");
            }
            ("lab-append-message", [chat, message, role]) => {
                let chat: ConversationId = parse_id(chat)?;
                let message: MessageId = parse_id(message)?;
                let role = MessageRole::parse(role.to_str().ok_or(StoreError::InvalidHistory)?)?;
                let sequence = db
                    .append_message(
                        uid,
                        &chat,
                        &message,
                        role,
                        body.as_deref().ok_or(StoreError::InvalidHistory)?,
                        now_ms()?,
                    )
                    .await?;
                println!("sequence={sequence}");
            }
            ("lab-list-chats", [] | [_]) => {
                let after: Option<ConversationId> = rest.first().map(parse_id).transpose()?;
                for chat in db.list_conversations(uid, after.as_ref(), 16).await? {
                    println!("chat={} created_ms={}", chat.id.as_str(), chat.created_ms);
                }
            }
            ("lab-read-messages", [chat, after]) => {
                let chat: ConversationId = parse_id(chat)?;
                for message in db
                    .read_messages(uid, &chat, parse_number(after)?, 16)
                    .await?
                {
                    // Escape control characters, terminal sequences and bidi controls.
                    // This is an explicit transcript read, not a diagnostic log.
                    println!(
                        "sequence={} message={} role={} created_ms={} body={}",
                        message.sequence,
                        message.id.as_str(),
                        message.role.as_str(),
                        message.created_ms,
                        message.body.escape_default()
                    );
                }
            }
            ("lab-delete-chat", [chat, _]) => {
                db.delete_conversation(uid, &parse_id::<ai_domain::Conversation>(chat)?, now_ms()?)
                    .await?;
                println!("logically deleted; no physical erasure certified");
            }
            _ => return Err(StoreError::InvalidHistory),
        }
        Ok::<(), StoreError>(())
    }
    .await;
    db.close().await;
    result?;
    Ok(true)
}
