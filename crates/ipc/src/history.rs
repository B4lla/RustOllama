//! Separate v1 local-owner history RPC. No provider, assistant writer or tool dispatch.
//! A request carries no owner claim; the host authenticates the OS peer and checks its explicit chat grant.
use crate::control::ControlError;
use ai_domain::{ConversationId, MessageId};
use prost::Message;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

pub const VERSION: u32 = 1;
/// Explicit, ordered, bounded conversation IDs. No wildcard, empty or duplicate entry.
pub const MAX_CHAT_GRANTS: usize = 16;
pub fn parse_chat_grants(raw: &str) -> Result<Vec<ConversationId>, ControlError> {
    if raw.len() > MAX_CHAT_GRANTS * 129 {
        return Err(ControlError::Invalid);
    }
    let mut ids = Vec::new();
    for part in raw.split(',') {
        let id = ConversationId::parse(part).map_err(|_| ControlError::Invalid)?;
        if ids.len() == MAX_CHAT_GRANTS || ids.contains(&id) {
            return Err(ControlError::Invalid);
        }
        ids.push(id);
    }
    if ids.is_empty() {
        return Err(ControlError::Invalid);
    }
    Ok(ids)
}
pub const MAX_BODY: usize = 65_536;
pub const MAX_TITLE: usize = 256;
pub const PAGE_SIZE: u32 = 4;
pub const MAX_FRAME: usize = 300 * 1024;
#[derive(Clone, Copy, Debug, PartialEq, Eq, prost::Enumeration)]
#[repr(i32)]
pub enum Operation {
    Unspecified = 0,
    ReadPage = 1,
    AppendUser = 2,
    Describe = 3,
    Create = 4,
    Rename = 5,
    Delete = 6,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, prost::Enumeration)]
#[repr(i32)]
pub enum Code {
    Unknown = 0,
    Ok = 1,
    Unavailable = 2,
}
#[derive(Clone, PartialEq, Message)]
pub struct Request {
    #[prost(uint32, tag = "1")]
    pub version: u32,
    #[prost(enumeration = "Operation", tag = "2")]
    pub operation: i32,
    #[prost(string, tag = "3")]
    pub chat: String,
    #[prost(uint64, tag = "4")]
    pub after: u64,
    #[prost(string, tag = "5")]
    pub message_id: String,
    #[prost(string, tag = "6")]
    pub body: String,
    #[prost(string, optional, tag = "7")]
    pub title: Option<String>,
    #[prost(message, optional, tag = "8")]
    pub expected: Option<ChatInfo>,
    #[prost(bool, tag = "9")]
    pub confirm: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, prost::Enumeration)]
#[repr(i32)]
pub enum ChatState {
    Unknown = 0,
    Absent = 1,
    Live = 2,
    Deleted = 3,
}
#[derive(Clone, PartialEq, Message)]
pub struct ChatInfo {
    #[prost(enumeration = "ChatState", tag = "1")]
    pub state: i32,
    #[prost(string, optional, tag = "2")]
    pub title: Option<String>,
    #[prost(uint64, tag = "3")]
    pub last_sequence: u64,
}
pub fn valid_title(t: &str) -> bool {
    !t.is_empty() && t.len() <= MAX_TITLE && t.trim() == t && !t.chars().any(char::is_control)
}
fn valid_info(i: &ChatInfo) -> bool {
    match ChatState::try_from(i.state) {
        Ok(ChatState::Live) => {
            i.last_sequence <= i64::MAX as u64 && i.title.as_deref().is_none_or(valid_title)
        }
        Ok(ChatState::Absent | ChatState::Deleted) => i.last_sequence == 0 && i.title.is_none(),
        _ => false,
    }
}
#[derive(Clone, PartialEq, Message)]
pub struct Entry {
    #[prost(uint64, tag = "1")]
    pub sequence: u64,
    #[prost(string, tag = "2")]
    pub id: String,
    #[prost(string, tag = "3")]
    pub role: String,
    #[prost(string, tag = "4")]
    pub body: String,
    #[prost(uint64, tag = "5")]
    pub created_ms: u64,
}
#[derive(Clone, PartialEq, Message)]
pub struct Reply {
    #[prost(uint32, tag = "1")]
    pub version: u32,
    #[prost(enumeration = "Operation", tag = "2")]
    pub operation: i32,
    #[prost(string, tag = "3")]
    pub chat: String,
    #[prost(enumeration = "Code", tag = "4")]
    pub code: i32,
    #[prost(uint64, tag = "5")]
    pub after: u64,
    #[prost(message, repeated, tag = "6")]
    pub entries: Vec<Entry>,
    #[prost(uint64, optional, tag = "7")]
    pub next: Option<u64>,
    #[prost(string, tag = "8")]
    pub message_id: String,
    #[prost(uint64, tag = "9")]
    pub committed_sequence: u64,
    #[prost(message, optional, tag = "10")]
    pub chat_info: Option<ChatInfo>,
}
pub fn validate_request(r: &Request) -> Result<Operation, ControlError> {
    if r.version != VERSION {
        return Err(ControlError::Incompatible);
    }
    ConversationId::parse(&r.chat).map_err(|_| ControlError::Invalid)?;
    let op = Operation::try_from(r.operation).map_err(|_| ControlError::Unsupported)?;
    let admin_fields = r.title.is_some() || r.expected.is_some() || r.confirm;
    let no_message = r.after == 0 && r.body.is_empty() && r.message_id.is_empty();
    match op {
        Operation::Describe if no_message && !admin_fields => Ok(op),
        Operation::Create | Operation::Rename | Operation::Delete if no_message && r.confirm => {
            let i = r
                .expected
                .as_ref()
                .filter(|i| valid_info(i))
                .ok_or(ControlError::Invalid)?;
            match op {
                Operation::Create
                    if i.state == ChatState::Absent as i32
                        && r.title.as_deref().is_some_and(valid_title) =>
                {
                    Ok(op)
                }
                Operation::Rename
                    if i.state == ChatState::Live as i32
                        && r.title.as_deref().is_some_and(valid_title) =>
                {
                    Ok(op)
                }
                Operation::Delete if i.state == ChatState::Live as i32 && r.title.is_none() => {
                    Ok(op)
                }
                _ => Err(ControlError::Invalid),
            }
        }
        Operation::ReadPage
            if !admin_fields
                && r.after <= i64::MAX as u64
                && r.body.is_empty()
                && r.message_id.is_empty() =>
        {
            Ok(op)
        }
        Operation::AppendUser
            if !admin_fields
                && r.after == 0
                && !r.body.trim().is_empty()
                && r.body.len() <= MAX_BODY =>
        {
            MessageId::parse(&r.message_id).map_err(|_| ControlError::Invalid)?;
            Ok(op)
        }
        Operation::Unspecified => Err(ControlError::Unsupported),
        _ => Err(ControlError::Invalid),
    }
}
pub fn validate_reply(request: &Request, r: &Reply) -> Result<(), ControlError> {
    let op = validate_request(request)?;
    if r.version != VERSION
        || r.operation != request.operation
        || r.chat != request.chat
        || r.after != request.after
        || r.message_id != request.message_id
    {
        return Err(ControlError::Invalid);
    }
    let code = Code::try_from(r.code).map_err(|_| ControlError::Invalid)?;
    if code == Code::Unavailable {
        return if r.entries.is_empty()
            && r.next.is_none()
            && r.committed_sequence == 0
            && r.chat_info.is_none()
        {
            Ok(())
        } else {
            Err(ControlError::Invalid)
        };
    }
    if code != Code::Ok {
        return Err(ControlError::Invalid);
    }
    match op {
        Operation::Describe | Operation::Create | Operation::Rename | Operation::Delete
            if r.entries.is_empty() && r.next.is_none() && r.committed_sequence == 0 =>
        {
            let i = r
                .chat_info
                .as_ref()
                .filter(|i| valid_info(i))
                .ok_or(ControlError::Invalid)?;
            match op {
                Operation::Describe => Ok(()),
                Operation::Create
                    if i.state == ChatState::Live as i32
                        && i.title == request.title
                        && i.last_sequence == 0 =>
                {
                    Ok(())
                }
                Operation::Rename
                    if i.state == ChatState::Live as i32
                        && i.title == request.title
                        && request
                            .expected
                            .as_ref()
                            .is_some_and(|e| e.last_sequence == i.last_sequence) =>
                {
                    Ok(())
                }
                Operation::Delete if i.state == ChatState::Deleted as i32 => Ok(()),
                _ => Err(ControlError::Invalid),
            }
        }
        Operation::AppendUser
            if r.chat_info.is_none()
                && r.entries.is_empty()
                && r.next.is_none()
                && r.committed_sequence > 0
                && r.committed_sequence <= i64::MAX as u64 =>
        {
            Ok(())
        }
        Operation::ReadPage
            if r.chat_info.is_none()
                && r.committed_sequence == 0
                && r.entries.len() <= PAGE_SIZE as usize =>
        {
            let mut last = request.after;
            for e in &r.entries {
                if e.sequence <= last
                    || e.sequence > i64::MAX as u64
                    || e.created_ms > i64::MAX as u64
                    || e.body.is_empty()
                    || e.body.len() > MAX_BODY
                    || !matches!(e.role.as_str(), "user" | "assistant")
                    || MessageId::parse(&e.id).is_err()
                {
                    return Err(ControlError::Invalid);
                }
                last = e.sequence;
            }
            if r.next
                .is_some_and(|n| n != last || r.entries.len() != PAGE_SIZE as usize)
            {
                return Err(ControlError::Invalid);
            }
            Ok(())
        }
        _ => Err(ControlError::Invalid),
    }
}
pub async fn receive<M: Message + Default>(
    reader: &mut (impl AsyncRead + Unpin),
) -> Result<M, ControlError> {
    let mut header = [0; 4];
    reader.read_exact(&mut header).await?;
    let len = u32::from_be_bytes(header) as usize;
    if len == 0 || len > MAX_FRAME {
        return Err(ControlError::Invalid);
    }
    let mut bytes = vec![0; len];
    reader.read_exact(&mut bytes).await?;
    M::decode(bytes.as_slice()).map_err(|_| ControlError::Invalid)
}
pub async fn send<M: Message>(
    writer: &mut (impl AsyncWrite + Unpin),
    message: &M,
) -> Result<(), ControlError> {
    let len = message.encoded_len();
    if len == 0 || len > MAX_FRAME {
        return Err(ControlError::Invalid);
    }
    writer.write_all(&(len as u32).to_be_bytes()).await?;
    writer.write_all(&message.encode_to_vec()).await?;
    writer.flush().await?;
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_chat_grants_reject_wildcard_duplicates_and_overflow() -> Result<(), ControlError> {
        assert_eq!(
            parse_chat_grants("b,a")?
                .iter()
                .map(|id| id.as_str())
                .collect::<Vec<_>>(),
            vec!["b", "a"]
        );
        for invalid in ["", "*", "a,a", "a,", "a, b"] {
            assert!(parse_chat_grants(invalid).is_err());
        }
        let oversized = (0..=MAX_CHAT_GRANTS)
            .map(|i| format!("c{i}"))
            .collect::<Vec<_>>()
            .join(",");
        assert!(parse_chat_grants(&oversized).is_err());
        Ok(())
    }
    #[test]
    fn rejects_cross_chat_reply_and_unrelated_fields() -> Result<(), ControlError> {
        let mut req = Request {
            version: VERSION,
            operation: Operation::AppendUser as i32,
            chat: "chat".into(),
            message_id: "m".into(),
            body: "hello".into(),
            ..Default::default()
        };
        assert_eq!(validate_request(&req)?, Operation::AppendUser);
        let mut reply = Reply {
            version: VERSION,
            operation: req.operation,
            chat: req.chat.clone(),
            message_id: req.message_id.clone(),
            code: Code::Ok as i32,
            committed_sequence: 1,
            ..Default::default()
        };
        validate_reply(&req, &reply)?;
        reply.chat = "other".into();
        assert!(validate_reply(&req, &reply).is_err());
        reply.chat = req.chat.clone();
        reply.committed_sequence = 0;
        assert!(validate_reply(&req, &reply).is_err());
        req.after = 1;
        assert!(validate_request(&req).is_err());
        req.after = 0;
        req.body = "x".repeat(MAX_BODY + 1);
        assert!(validate_request(&req).is_err());
        Ok(())
    }
    #[test]
    fn admin_requires_explicit_review_and_rejects_wrong_receipt() -> Result<(), ControlError> {
        let mut r = Request {
            version: VERSION,
            operation: Operation::Rename as i32,
            chat: "chat".into(),
            title: Some("New".into()),
            expected: Some(ChatInfo {
                state: ChatState::Live as i32,
                title: Some("Old".into()),
                last_sequence: 3,
            }),
            ..Default::default()
        };
        assert!(validate_request(&r).is_err());
        r.confirm = true;
        assert_eq!(validate_request(&r)?, Operation::Rename);
        let mut reply = Reply {
            version: VERSION,
            operation: r.operation,
            chat: r.chat.clone(),
            code: Code::Ok as i32,
            chat_info: Some(ChatInfo {
                state: ChatState::Live as i32,
                title: r.title.clone(),
                last_sequence: 3,
            }),
            ..Default::default()
        };
        validate_reply(&r, &reply)?;
        if let Some(i) = &mut reply.chat_info {
            i.last_sequence = 4;
        }
        assert!(validate_reply(&r, &reply).is_err());
        r.operation = Operation::ReadPage as i32;
        assert!(validate_request(&r).is_err());
        Ok(())
    }
    #[tokio::test]
    async fn frame_rejects_oversized_length() -> Result<(), ControlError> {
        let (mut client, mut server) = tokio::io::duplex(16);
        client
            .write_all(&((MAX_FRAME + 1) as u32).to_be_bytes())
            .await?;
        assert!(receive::<Request>(&mut server).await.is_err());
        Ok(())
    }
}
