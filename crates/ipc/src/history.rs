//! Separate v1 local-owner history RPC. No provider, assistant writer or tool dispatch.
//! A request carries no owner claim; the host authenticates the OS peer and checks its explicit chat grant.
use crate::control::ControlError;
use ai_domain::{ConversationId,MessageId};
use prost::Message;
use tokio::io::{AsyncRead,AsyncReadExt,AsyncWrite,AsyncWriteExt};

pub const VERSION:u32=1;
pub const MAX_BODY:usize=65_536;
pub const PAGE_SIZE:u32=4;
pub const MAX_FRAME:usize=300*1024;
#[derive(Clone,Copy,Debug,PartialEq,Eq,prost::Enumeration)]
#[repr(i32)]
pub enum Operation{Unspecified=0,ReadPage=1,AppendUser=2}
#[derive(Clone,Copy,Debug,PartialEq,Eq,prost::Enumeration)]
#[repr(i32)]
pub enum Code{Unknown=0,Ok=1,Unavailable=2}
#[derive(Clone,PartialEq,Message)]
pub struct Request{
    #[prost(uint32,tag="1")] pub version:u32,
    #[prost(enumeration="Operation",tag="2")] pub operation:i32,
    #[prost(string,tag="3")] pub chat:String,
    #[prost(uint64,tag="4")] pub after:u64,
    #[prost(string,tag="5")] pub message_id:String,
    #[prost(string,tag="6")] pub body:String,
}
#[derive(Clone,PartialEq,Message)]
pub struct Entry{
    #[prost(uint64,tag="1")] pub sequence:u64,
    #[prost(string,tag="2")] pub id:String,
    #[prost(string,tag="3")] pub role:String,
    #[prost(string,tag="4")] pub body:String,
    #[prost(uint64,tag="5")] pub created_ms:u64,
}
#[derive(Clone,PartialEq,Message)]
pub struct Reply{
    #[prost(uint32,tag="1")] pub version:u32,
    #[prost(enumeration="Operation",tag="2")] pub operation:i32,
    #[prost(string,tag="3")] pub chat:String,
    #[prost(enumeration="Code",tag="4")] pub code:i32,
    #[prost(uint64,tag="5")] pub after:u64,
    #[prost(message,repeated,tag="6")] pub entries:Vec<Entry>,
    #[prost(uint64,optional,tag="7")] pub next:Option<u64>,
    #[prost(string,tag="8")] pub message_id:String,
    #[prost(uint64,tag="9")] pub committed_sequence:u64,
}
pub fn validate_request(r:&Request)->Result<Operation,ControlError>{
    if r.version!=VERSION{return Err(ControlError::Incompatible);}
    ConversationId::parse(&r.chat).map_err(|_|ControlError::Invalid)?;
    let op=Operation::try_from(r.operation).map_err(|_|ControlError::Unsupported)?;
    match op{
        Operation::ReadPage if r.after<=i64::MAX as u64&&r.body.is_empty()&&r.message_id.is_empty()=>Ok(op),
        Operation::AppendUser if r.after==0&&!r.body.trim().is_empty()&&r.body.len()<=MAX_BODY=>{
            MessageId::parse(&r.message_id).map_err(|_|ControlError::Invalid)?;Ok(op)
        }
        Operation::Unspecified=>Err(ControlError::Unsupported),
        _=>Err(ControlError::Invalid),
    }
}
pub fn validate_reply(request:&Request,r:&Reply)->Result<(),ControlError>{
    let op=validate_request(request)?;
    if r.version!=VERSION||r.operation!=request.operation||r.chat!=request.chat||r.after!=request.after||r.message_id!=request.message_id{
        return Err(ControlError::Invalid);
    }
    let code=Code::try_from(r.code).map_err(|_|ControlError::Invalid)?;
    if code==Code::Unavailable{
        return if r.entries.is_empty()&&r.next.is_none()&&r.committed_sequence==0{Ok(())}else{Err(ControlError::Invalid)};
    }
    if code!=Code::Ok{return Err(ControlError::Invalid);}
    match op{
        Operation::AppendUser if r.entries.is_empty()&&r.next.is_none()&&r.committed_sequence>0&&r.committed_sequence<=i64::MAX as u64=>Ok(()),
        Operation::ReadPage if r.committed_sequence==0&&r.entries.len()<=PAGE_SIZE as usize=>{
            let mut last=request.after;
            for e in &r.entries{
                if e.sequence<=last||e.sequence>i64::MAX as u64||e.created_ms>i64::MAX as u64||e.body.is_empty()||e.body.len()>MAX_BODY||
                    !matches!(e.role.as_str(),"user"|"assistant")||MessageId::parse(&e.id).is_err(){return Err(ControlError::Invalid);}
                last=e.sequence;
            }
            if r.next.is_some_and(|n|n!=last||r.entries.len()!=PAGE_SIZE as usize){return Err(ControlError::Invalid);}
            Ok(())
        }
        _=>Err(ControlError::Invalid),
    }
}
pub async fn receive<M:Message+Default>(reader:&mut(impl AsyncRead+Unpin))->Result<M,ControlError>{
    let mut header=[0;4];reader.read_exact(&mut header).await?;
    let len=u32::from_be_bytes(header) as usize;
    if len==0||len>MAX_FRAME{return Err(ControlError::Invalid);}
    let mut bytes=vec![0;len];reader.read_exact(&mut bytes).await?;
    M::decode(bytes.as_slice()).map_err(|_|ControlError::Invalid)
}
pub async fn send<M:Message>(writer:&mut(impl AsyncWrite+Unpin),message:&M)->Result<(),ControlError>{
    let len=message.encoded_len();if len==0||len>MAX_FRAME{return Err(ControlError::Invalid);}
    writer.write_all(&(len as u32).to_be_bytes()).await?;writer.write_all(&message.encode_to_vec()).await?;
    writer.flush().await?;Ok(())
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn rejects_cross_chat_reply_and_unrelated_fields()->Result<(),ControlError>{
        let mut req=Request{version:VERSION,operation:Operation::AppendUser as i32,chat:"chat".into(),message_id:"m".into(),body:"hello".into(),..Default::default()};
        assert_eq!(validate_request(&req)?,Operation::AppendUser);
        let mut reply=Reply{version:VERSION,operation:req.operation,chat:req.chat.clone(),message_id:req.message_id.clone(),code:Code::Ok as i32,committed_sequence:1,..Default::default()};
        validate_reply(&req,&reply)?;reply.chat="other".into();assert!(validate_reply(&req,&reply).is_err());
        reply.chat=req.chat.clone();reply.committed_sequence=0;assert!(validate_reply(&req,&reply).is_err());
        req.after=1;assert!(validate_request(&req).is_err());req.after=0;req.body="x".repeat(MAX_BODY+1);assert!(validate_request(&req).is_err());Ok(())
    }
    #[tokio::test]async fn frame_rejects_oversized_length()->Result<(),ControlError>{
        let (mut client,mut server)=tokio::io::duplex(16);
        client.write_all(&((MAX_FRAME+1) as u32).to_be_bytes()).await?;
        assert!(receive::<Request>(&mut server).await.is_err());Ok(())
    }
}
