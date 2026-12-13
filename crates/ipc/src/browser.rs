//! Separate v1 same-UID browser RPC. Host owns authorization and scope.
//! Deliberately excludes approval, provider export, network fetch and execution.
use crate::control::ControlError;
use ai_domain::SessionId;
use prost::Message;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

pub const VERSION: u32 = 1;
pub const MAX_FRAME: usize = 1024 * 1024;
pub const MAX_IMPORT: usize = 512 * 1024;

#[derive(Clone, Copy, PartialEq, Eq, Debug, prost::Enumeration)]
#[repr(i32)]
pub enum Operation {
    Unspecified = 0,
    Attach = 1,
    Tabs = 2,
    OpenTab = 3,
    SelectTab = 4,
    CloseTab = 5,
    Back = 6,
    Forward = 7,
    Close = 8,
    ImportPage = 9,
    ImportSearch = 10,
    Page = 11,
    Find = 12,
    ContextInventory = 13,
    ReloadPage = 14,
    ReloadSearch = 15,
    Excerpt = 16,
    SelectResult = 17,
    OpenResult = 18,
    ImportLocal = 19,
    ReloadLocal = 20,
    Reset = 21,
    Fragments = 22,
    Fragment = 23,
    PreviewFrame = 24,
    StaticFrame = 25,
    ReviewLines = 26,
    ReviewFragment = 27,
    DisableContext = 28,
    RemoveContext = 29,
    ClearContext = 30,
    IsolatedHtmlFrame = 31,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug, prost::Enumeration)]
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
    #[prost(uint64, tag = "2")]
    pub sequence: u64,
    #[prost(enumeration = "Operation", tag = "3")]
    pub operation: i32,
    #[prost(string, tag = "4")]
    pub session: String,
    #[prost(uint64, tag = "5")]
    pub handle: u64,
    #[prost(uint64, tag = "6")]
    pub revision: u64,
    #[prost(uint64, tag = "7")]
    pub tab: u64,
    #[prost(uint32, tag = "8")]
    pub start: u32,
    #[prost(uint32, tag = "9")]
    pub count: u32,
    #[prost(string, tag = "10")]
    pub query: String,
    #[prost(bytes = "vec", tag = "11")]
    pub receipt: Vec<u8>,
    #[prost(string, tag = "12")]
    pub sha256: String,
    #[prost(string, tag = "13")]
    pub relative_path: String,
    #[prost(string, tag = "14")]
    pub render_kind: String,
    #[prost(string, tag = "15")]
    pub context_snapshot: String,
    #[prost(string, repeated, tag = "16")]
    pub context_ids: Vec<String>,
}
#[derive(Clone, PartialEq, Message)]
pub struct Reply {
    #[prost(uint32, tag = "1")]
    pub version: u32,
    #[prost(uint64, tag = "2")]
    pub sequence: u64,
    #[prost(enumeration = "Code", tag = "3")]
    pub code: i32,
    #[prost(uint64, tag = "4")]
    pub handle: u64,
    #[prost(uint64, tag = "5")]
    pub revision: u64,
    // Bounded UTF-8 data envelope, never a trusted instruction or permission.
    #[prost(bytes = "vec", tag = "6")]
    pub data: Vec<u8>,
}

pub fn validate_request(request: &Request) -> Result<Operation, ControlError> {
    let invalid = ControlError::Invalid;
    if request.version != VERSION || request.sequence == 0 {
        return Err(invalid);
    }
    let op = Operation::try_from(request.operation).map_err(|_| ControlError::Unsupported)?;
    if op == Operation::Unspecified {
        return Err(ControlError::Unsupported);
    }
    if op == Operation::Attach {
        SessionId::parse(&request.session).map_err(|_| ControlError::Invalid)?;
        if request.handle != 0 || request.revision != 0 || request.sequence != 1 {
            return Err(ControlError::Invalid);
        }
    } else if request.handle == 0 || !request.session.is_empty() {
        return Err(ControlError::Invalid);
    }
    let needs_tab = matches!(op, Operation::SelectTab | Operation::CloseTab);
    let needs_index = matches!(
        op,
        Operation::SelectResult
            | Operation::OpenResult
            | Operation::Fragment
            | Operation::ReviewFragment
    );
    let needs_page = matches!(
        op,
        Operation::Page | Operation::Excerpt | Operation::ReviewLines
    );
    let needs_query = matches!(op, Operation::Find | Operation::Fragments);
    let needs_local = matches!(op, Operation::ImportLocal | Operation::ReloadLocal);
    let needs_receipt = matches!(
        op,
        Operation::ImportPage
            | Operation::ImportSearch
            | Operation::ReloadPage
            | Operation::ReloadSearch
            | Operation::OpenResult
            | Operation::ImportLocal
            | Operation::ReloadLocal
    );
    if needs_index {
        if request.tab > 127 {
            return Err(ControlError::Invalid);
        }
    } else if needs_tab != (request.tab > 0) {
        return Err(ControlError::Invalid);
    }
    if needs_page {
        if request.start == 0 || !(1..=32).contains(&request.count) {
            return Err(ControlError::Invalid);
        }
    } else if op == Operation::PreviewFrame {
        if request.start == 0 || request.count != 0 {
            return Err(ControlError::Invalid);
        }
    } else if request.start != 0 || request.count != 0 {
        return Err(ControlError::Invalid);
    }
    if needs_query {
        if request.query.is_empty()
            || request.query.len() > 256
            || request.query.chars().any(char::is_control)
        {
            return Err(ControlError::Invalid);
        }
    } else if !request.query.is_empty() {
        return Err(ControlError::Invalid);
    }
    if needs_receipt {
        if request.receipt.is_empty()
            || request.receipt.len() > MAX_IMPORT
            || request.sha256.len() != 64
            || !request
                .sha256
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(ControlError::Invalid);
        }
    } else if !request.receipt.is_empty() || !request.sha256.is_empty() {
        return Err(ControlError::Invalid);
    }
    if needs_local {
        if request.relative_path.is_empty()
            || request.relative_path.len() > 1024
            || request.relative_path.chars().any(char::is_control)
            || !matches!(
                request.render_kind.as_str(),
                "text" | "markdown_source" | "code_source"
            )
        {
            return Err(ControlError::Invalid);
        }
    } else if !request.relative_path.is_empty() || !request.render_kind.is_empty() {
        return Err(ControlError::Invalid);
    }
    if matches!(op, Operation::RemoveContext | Operation::ClearContext) {
        let hash = |s: &str| {
            s.len() == 64
                && s.bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        };
        if !hash(&request.context_snapshot) {
            return Err(ControlError::Invalid);
        }
        if op == Operation::RemoveContext {
            let unique: std::collections::BTreeSet<_> = request.context_ids.iter().collect();
            if unique.is_empty()
                || unique.len() > 64
                || unique.len() != request.context_ids.len()
                || request
                    .context_ids
                    .iter()
                    .any(|id| !id.strip_prefix("browser-").is_some_and(hash))
            {
                return Err(ControlError::Invalid);
            }
        } else if !request.context_ids.is_empty() {
            return Err(ControlError::Invalid);
        }
    } else if !request.context_snapshot.is_empty() || !request.context_ids.is_empty() {
        return Err(ControlError::Invalid);
    }
    Ok(op)
}

pub fn validate_reply(sequence: u64, reply: &Reply) -> Result<(), ControlError> {
    if reply.version != VERSION
        || sequence == 0
        || reply.sequence != sequence
        || reply.data.len() > MAX_FRAME - 128
        || std::str::from_utf8(&reply.data).is_err()
    {
        return Err(ControlError::Invalid);
    }
    match Code::try_from(reply.code) {
        Ok(Code::Ok) if reply.handle > 0 => Ok(()),
        Ok(Code::Unavailable)
            if reply.handle == 0 && reply.revision == 0 && reply.data.is_empty() =>
        {
            Ok(())
        }
        _ => Err(ControlError::Invalid),
    }
}
async fn receive<M: Message + Default>(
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
async fn send<M: Message>(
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
pub async fn receive_request(
    reader: &mut (impl AsyncRead + Unpin),
) -> Result<Request, ControlError> {
    let r = receive(reader).await?;
    validate_request(&r)?;
    Ok(r)
}
pub async fn send_request(
    writer: &mut (impl AsyncWrite + Unpin),
    request: &Request,
) -> Result<(), ControlError> {
    validate_request(request)?;
    send(writer, request).await
}
pub async fn receive_reply(reader: &mut (impl AsyncRead + Unpin)) -> Result<Reply, ControlError> {
    receive(reader).await
}
pub async fn send_reply(
    writer: &mut (impl AsyncWrite + Unpin),
    reply: &Reply,
) -> Result<(), ControlError> {
    send(writer, reply).await
}

// Synchronous framing over inherited pipes; no public endpoint.
// The parent owns deadlines and process lifetime.
fn read_sync<M: Message + Default>(
    reader: &mut impl std::io::Read,
) -> Result<Option<M>, ControlError> {
    let mut header = [0; 4];
    loop {
        match reader.read(&mut header[..1]) {
            Ok(0) => return Ok(None),
            Ok(_) => break,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e.into()),
        }
    }
    reader.read_exact(&mut header[1..])?;
    let len = u32::from_be_bytes(header) as usize;
    if len == 0 || len > MAX_FRAME {
        return Err(ControlError::Invalid);
    }
    let mut bytes = vec![0; len];
    reader.read_exact(&mut bytes)?;
    M::decode(bytes.as_slice())
        .map(Some)
        .map_err(|_| ControlError::Invalid)
}
fn write_sync<M: Message>(
    writer: &mut impl std::io::Write,
    message: &M,
) -> Result<(), ControlError> {
    let len = message.encoded_len();
    if len == 0 || len > MAX_FRAME {
        return Err(ControlError::Invalid);
    }
    writer.write_all(&(len as u32).to_be_bytes())?;
    writer.write_all(&message.encode_to_vec())?;
    writer.flush()?;
    Ok(())
}
pub fn read_owned_request(
    reader: &mut impl std::io::Read,
) -> Result<Option<Request>, ControlError> {
    let request: Option<Request> = read_sync(reader)?;
    if let Some(ref r) = request {
        validate_request(r)?;
    }
    Ok(request)
}
pub fn write_owned_request(
    writer: &mut impl std::io::Write,
    request: &Request,
) -> Result<(), ControlError> {
    validate_request(request)?;
    write_sync(writer, request)
}
pub fn read_owned_reply(
    reader: &mut impl std::io::Read,
    sequence: u64,
) -> Result<Reply, ControlError> {
    let reply: Reply = read_sync(reader)?.ok_or(ControlError::Unavailable)?;
    validate_reply(sequence, &reply)?;
    Ok(reply)
}
pub fn write_owned_reply(
    writer: &mut impl std::io::Write,
    reply: &Reply,
) -> Result<(), ControlError> {
    validate_reply(reply.sequence, reply)?;
    write_sync(writer, reply)
}

#[cfg(test)]
mod owned_tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn owned_frames_round_trip_and_reject_truncation() -> Result<(), ControlError> {
        let request = Request {
            version: VERSION,
            sequence: 1,
            operation: Operation::Attach as i32,
            session: "owned-session".into(),
            ..Default::default()
        };
        let mut bytes = Vec::new();
        write_owned_request(&mut bytes, &request)?;
        assert_eq!(read_owned_request(&mut Cursor::new(&bytes))?, Some(request));
        assert!(read_owned_request(&mut Cursor::new(&bytes[..bytes.len() - 1])).is_err());
        assert!(
            read_owned_request(&mut Cursor::new(((MAX_FRAME + 1) as u32).to_be_bytes())).is_err()
        );
        assert!(read_owned_request(&mut Cursor::new(Vec::<u8>::new()))?.is_none());
        Ok(())
    }

    #[test]
    fn context_removal_requires_exact_snapshot_and_unique_ids() -> Result<(), ControlError> {
        let id = format!("browser-{}", "b".repeat(64));
        let mut r = Request {
            version: VERSION,
            sequence: 2,
            handle: 1,
            operation: Operation::RemoveContext as i32,
            context_snapshot: "a".repeat(64),
            context_ids: vec![id.clone()],
            ..Default::default()
        };
        assert_eq!(validate_request(&r)?, Operation::RemoveContext);
        r.context_ids.push(id);
        assert!(validate_request(&r).is_err());
        r.context_ids.clear();
        assert!(validate_request(&r).is_err());
        r.operation = Operation::ClearContext as i32;
        assert_eq!(validate_request(&r)?, Operation::ClearContext);
        r.context_snapshot.clear();
        assert!(validate_request(&r).is_err());
        r.context_snapshot = "a".repeat(64);
        r.operation = Operation::Tabs as i32;
        assert!(validate_request(&r).is_err());
        Ok(())
    }

    #[test]
    fn local_import_requires_inert_kind_and_no_unrelated_fields() -> Result<(), ControlError> {
        let mut request = Request {
            version: VERSION,
            sequence: 2,
            operation: Operation::ImportLocal as i32,
            handle: 1,
            receipt: b"hello".to_vec(),
            sha256: "a".repeat(64),
            relative_path: "source.txt".into(),
            render_kind: "text".into(),
            ..Default::default()
        };
        assert_eq!(validate_request(&request)?, Operation::ImportLocal);
        request.render_kind = "script".into();
        assert!(validate_request(&request).is_err());
        request.render_kind = "text".into();
        request.query = "unexpected".into();
        assert!(validate_request(&request).is_err());
        Ok(())
    }
}
