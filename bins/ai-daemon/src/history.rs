//! Explicit offline fixture commands only. No chat IPC or automatic export.
use crate::{now_ms, parse_id, parse_number};
use ai_domain::{ConversationId, MessageId};
use ai_persistence::{
    Instance, MAX_CONVERSATION_TITLE_BYTES, MAX_MESSAGE_BYTES, MessageRole, StoreError,
};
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

// Read bounded UTF-8 before acquiring the store lease; do not strip or log data.
pub(super) fn read_label(limit: usize, invalid: StoreError) -> Result<String, StoreError> {
    let mut bytes = Vec::new();
    io::stdin()
        .lock()
        .take((limit + 1) as u64)
        .read_to_end(&mut bytes)?;
    if bytes.is_empty() || bytes.len() > limit {
        return Err(invalid);
    }
    String::from_utf8(bytes).map_err(|_| invalid)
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
            | "lab-create-named-chat"
            | "lab-rename-chat"
            | "lab-list-named-chats"
            | "lab-append-message"
            | "lab-list-chats"
            | "lab-read-messages"
            | "lab-delete-chat"
    ) {
        return Ok(false);
    }
    // Validate shape and read stdin before taking the exclusive DB lease.
    let body = match (command, rest) {
        ("lab-create-chat", [_])
        | ("lab-list-chats" | "lab-list-named-chats", [] | [_])
        | ("lab-read-messages", [_, _]) => None,
        ("lab-delete-chat", [_, confirm]) if confirm == "--confirm" => None,
        ("lab-create-named-chat" | "lab-rename-chat", [_]) => Some(read_label(
            MAX_CONVERSATION_TITLE_BYTES,
            StoreError::InvalidConversationTitle,
        )?),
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
            ("lab-create-named-chat", [chat]) => {
                db.create_named_conversation(
                    uid,
                    &parse_id::<ai_domain::Conversation>(chat)?,
                    body.as_deref()
                        .ok_or(StoreError::InvalidConversationTitle)?,
                    now_ms()?,
                )
                .await?;
                println!("created");
            }
            ("lab-rename-chat", [chat]) => {
                db.rename_conversation(
                    uid,
                    &parse_id::<ai_domain::Conversation>(chat)?,
                    body.as_deref()
                        .ok_or(StoreError::InvalidConversationTitle)?,
                )
                .await?;
                println!("renamed");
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
            ("lab-list-chats" | "lab-list-named-chats", [] | [_]) => {
                let after: Option<ConversationId> = rest.first().map(parse_id).transpose()?;
                for chat in db.list_conversations(uid, after.as_ref(), 16).await? {
                    if command == "lab-list-named-chats" {
                        // Only the explicit named listing exports presentation text.
                        // Escape terminal/bidi controls and preserve an absent title.
                        match chat.title.as_deref() {
                            Some(title) => println!(
                                "chat={} created_ms={} title={}",
                                chat.id.as_str(),
                                chat.created_ms,
                                title.escape_default()
                            ),
                            None => println!(
                                "chat={} created_ms={} title_absent=true",
                                chat.id.as_str(),
                                chat.created_ms
                            ),
                        }
                    } else {
                        println!("chat={} created_ms={}", chat.id.as_str(), chat.created_ms);
                    }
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
