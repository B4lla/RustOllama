//! Bounded canonical composer endpoint retained by the native Codex host.
//! No second F01 lease, chat administration, assistant write or provider
//! dispatch. The authenticated peer can only read and append user text to
//! the already bound conversation; the native owner reviews sends separately.
use super::{Error, ExpectedBinding};
use ai_domain::{ConversationId, MessageId};
use ai_ipc::{
    control::ControlError,
    history::{self, Code, Entry, Operation, Reply, Request},
    linux::{self, Listener},
};
use ai_persistence::{BrowserSessionScope, Instance, MessageRole, StoreError};
use std::{sync::Arc, time::Duration};

pub(super) struct Endpoint {
    listener: Listener,
    db: Arc<Instance>,
    uid: u32,
    scope: BrowserSessionScope,
}
fn admitted(r: &Request, chat: &ConversationId) -> Result<Operation, StoreError> {
    let op = history::validate_request(r).map_err(|_| StoreError::InvalidHistory)?;
    if r.chat != chat.as_str() || !matches!(op, Operation::ReadPage | Operation::AppendUser) {
        return Err(StoreError::HistoryUnavailable);
    }
    Ok(op)
}
async fn scope(
    db: &Instance, uid: u32, expected: &ExpectedBinding,
) -> Result<BrowserSessionScope, Error> {
    let scope = db.browser_session_scope(uid, &expected.session).await?.ok_or(Error::Scope)?;
    let run = db.run_session(uid, &expected.run).await?.ok_or(Error::Scope)?;
    if run.session != expected.session || run.conversation != scope.conversation ||
        run.project.as_ref().is_none_or(|p|p.workspace!=scope.workspace||p.project!=scope.project) {
        return Err(Error::Scope);
    }
    Ok(scope)
}
fn unavailable(r: &Request) -> Reply {
    Reply {
        version: history::VERSION,
        operation: r.operation,
        chat: r.chat.clone(),
        after: r.after,
        message_id: r.message_id.clone(),
        code: Code::Unavailable as i32,
        ..Default::default()
    }
}
impl Endpoint {
    pub(super) async fn bind(
        db: Arc<Instance>, expected: &ExpectedBinding,
    ) -> Result<Self, super::runtime_host::HostError> {
        let uid = linux::local_uid()?;
        let scope = scope(&db, uid, expected).await?;
        if !db.history_available(uid, &scope.conversation).await.map_err(Error::from)? {
            return Err(Error::Scope.into());
        }
        let listener = Listener::bind_history(db.instance_directory())?;
        Ok(Self {listener, db, uid, scope})
    }
    pub(super) fn same_instance(&self, db: &Instance) -> bool {
        std::ptr::eq(self.db.as_ref(),db)
    }
    async fn dispatch(
        &self, expected: &ExpectedBinding, uid: u32, r: Request, now: u64,
    ) -> Reply {
        let mut reply = unavailable(&r);
        if uid != self.uid || expected.session != self.scope.session {return reply;}
        let Ok(op) = admitted(&r, &self.scope.conversation) else {return reply;};
        let result = async {
            if scope(&self.db, uid, expected).await.ok().as_ref()!=Some(&self.scope) {
                return Err(StoreError::HistoryUnavailable);
            }
            if !self.db.history_available(uid,&self.scope.conversation).await? {
                return Err(StoreError::HistoryUnavailable);
            }
            match op {
                Operation::ReadPage=>{
                    let mut rows=self.db.read_messages(uid,&self.scope.conversation,r.after,history::PAGE_SIZE+1).await?;
                    if rows.len()>history::PAGE_SIZE as usize {
                        rows.truncate(history::PAGE_SIZE as usize);
                        reply.next=rows.last().map(|m|m.sequence);
                    }
                    reply.entries=rows.into_iter().map(|m|Entry{
                        sequence:m.sequence,id:m.id.as_str().into(),role:m.role.as_str().into(),
                        body:m.body,created_ms:m.created_ms,
                    }).collect();
                }
                Operation::AppendUser=>{
                    let id=MessageId::parse(&r.message_id).map_err(|_|StoreError::InvalidHistory)?;
                    if now==u64::MAX{return Err(StoreError::InvalidHistory);}
                    reply.committed_sequence=self.db.append_message(
                        uid,&self.scope.conversation,&id,MessageRole::User,&r.body,now,
                    ).await?;
                }
                _=>return Err(StoreError::InvalidHistory),
            }
            Ok::<(),StoreError>(())
        }.await;
        if result.is_err(){return unavailable(&r);}
        reply.code=Code::Ok as i32;
        reply
    }
    pub(super) async fn serve(
        &self, expected: &ExpectedBinding, mut clock: impl FnMut()->u64,
    ) -> Result<bool,ControlError>{
        let peer=match tokio::time::timeout(Duration::from_millis(5),self.listener.accept()).await{
            Err(_)=>return Ok(false),
            Ok(Err(ControlError::Identity))=>return Ok(false),
            Ok(Err(e))=>return Err(e),
            Ok(Ok(peer))=>peer,
        };
        // This is an idempotent local append, not native/provider I/O.
        // On timeout the GUI retries only its exact original ID and body.
        let result=tokio::time::timeout(Duration::from_millis(100),
            linux::history_session(peer,|uid,r|self.dispatch(expected,uid,r,clock()))).await;
        Ok(matches!(result,Ok(Ok(()))))
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn exact_conversation_and_no_admin(){
        let chat=ConversationId::parse("chat").unwrap_or_else(|e|panic!("{e:?}"));
        let mut r=Request{version:history::VERSION,operation:Operation::AppendUser as i32,
            chat:"chat".into(),message_id:"m".into(),body:"hello".into(),..Default::default()};
        assert!(matches!(admitted(&r,&chat),Ok(Operation::AppendUser)));
        r.chat="other".into();assert!(admitted(&r,&chat).is_err());
        r.chat="chat".into();r.operation=Operation::Describe as i32;r.message_id.clear();r.body.clear();
        assert!(admitted(&r,&chat).is_err());
    }
}
