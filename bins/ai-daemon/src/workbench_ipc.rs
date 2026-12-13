//! Opt-in combined local-owner host. One Instance, independent bounded chat and preference grants.
//! No shared wildcard authority, provider dispatch or application authentication.
use crate::{history_ipc, preferences_ipc, stop_signals::StopSignals};
use ai_domain::ConversationId;
use ai_ipc::{control::ControlError, linux};
use ai_persistence::{Instance, PreferenceScope, StoreError};
use std::path::Path;

#[derive(Clone)]
struct Grants {
    chats: Vec<ConversationId>,
    chat_admin: bool,
    preferences: PreferenceScope,
}
impl Grants {
    async fn validate(&self, db: &Instance, uid: u32) -> Result<(), StoreError> {
        if self.chats.is_empty() || self.chats.len() > ai_ipc::history::MAX_CHAT_GRANTS {
            return Err(StoreError::HistoryUnavailable);
        }
        for (i, chat) in self.chats.iter().enumerate() {
            if self.chats[..i].contains(chat) {
                return Err(StoreError::HistoryUnavailable);
            }
            history_ipc::validate_grant(db, uid, chat, self.chat_admin).await?;
        }
        preferences_ipc::validate_grant(db, uid, &self.preferences).await
    }
}
enum Accepted {
    History(Result<linux::AuthenticatedPeer, ControlError>),
    Preferences(Result<linux::AuthenticatedPeer, ControlError>),
}
struct Endpoints {
    history: linux::Listener,
    preferences: linux::Listener,
}
impl Endpoints {
    fn bind(dir: &Path) -> Result<Self, ControlError> {
        // If binding preferences fails, history is dropped before returning.
        let history = linux::Listener::bind_history(dir)?;
        let preferences = linux::Listener::bind_preferences(dir)?;
        Ok(Self {
            history,
            preferences,
        })
    }
    async fn accept(&self) -> Accepted {
        // Unbiased select between services; shutdown is prioritized separately.
        tokio::select! {
            r=self.history.accept()=>Accepted::History(r),
            r=self.preferences.accept()=>Accepted::Preferences(r),
        }
    }
}
async fn dispatch_history(
    db: &mut Instance,
    uid: u32,
    grants: &Grants,
    r: ai_ipc::history::Request,
) -> ai_ipc::history::Reply {
    let Some(chat) = grants.chats.iter().find(|c| c.as_str() == r.chat) else {
        return ai_ipc::history::Reply {
            version: ai_ipc::history::VERSION,
            operation: r.operation,
            chat: r.chat,
            after: r.after,
            message_id: r.message_id,
            code: ai_ipc::history::Code::Unavailable as i32,
            ..Default::default()
        };
    };
    history_ipc::dispatch(db, uid, chat, grants.chat_admin, r).await
}
async fn handle(
    db: &mut Instance,
    grants: &Grants,
    accepted: Accepted,
) -> Result<(), ControlError> {
    match accepted {
        Accepted::History(Ok(peer)) => {
            // Drain admitted writes. No select/timeout around database dispatch.
            let _ =
                linux::history_session(peer, |uid, r| dispatch_history(db, uid, grants, r)).await;
        }
        Accepted::Preferences(Ok(peer)) => {
            let _ = linux::preferences_session(peer, |uid, r| {
                preferences_ipc::dispatch(db, uid, &grants.preferences, r)
            })
            .await;
        }
        Accepted::History(Err(ControlError::Identity))
        | Accepted::Preferences(Err(ControlError::Identity)) => {}
        Accepted::History(Err(e)) | Accepted::Preferences(Err(e)) => return Err(e),
    }
    Ok(())
}
pub(super) async fn serve(
    dir: &Path,
    chats: Vec<ConversationId>,
    chat_admin: bool,
    preferences: PreferenceScope,
) -> Result<(), Box<dyn std::error::Error>> {
    let grants = Grants {
        chats,
        chat_admin,
        preferences,
    };
    let mut signals = StopSignals::register()?;
    let dir = linux::checked_directory(dir)?;
    let uid = linux::local_uid()?;
    let mut db = Instance::open(&dir).await?;
    let result=async{
        grants.validate(&db,uid).await?;
        if signals.stop_pending().await{return Ok(());}
        let endpoints=Endpoints::bind(&dir)?;
        println!("workbench_ipc=ready history_grants={} chat_admin={chat_admin} preferences=one_scope provider_invoked=false",grants.chats.len());
        loop{
            let accepted=tokio::select!{biased;_=signals.wait()=>break,r=endpoints.accept()=>r};
            handle(&mut db,&grants,accepted).await?;
        }
        // Endpoints are dropped before the exclusive Instance lease is released.
        Ok::<(),Box<dyn std::error::Error>>(())
    }.await;
    db.close().await;
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use ai_domain::OwnerId;
    use ai_ipc::{history as h, preferences as p};
    use std::{fs, os::unix::fs::PermissionsExt};
    #[tokio::test]
    async fn multiple_chat_grants_do_not_expose_unlisted_conversations()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
        let mut db = Instance::initialize(dir.path()).await?;
        let uid = linux::local_uid()?;
        db.bind_local_owner(uid, &OwnerId::parse("owner")?).await?;
        let a = ConversationId::parse("a")?;
        let b = ConversationId::parse("b")?;
        let hidden = ConversationId::parse("hidden")?;
        for c in [&a, &b, &hidden] {
            db.create_conversation(uid, c, 1).await?;
        }
        let grants = Grants {
            chats: vec![a.clone(), b.clone()],
            chat_admin: false,
            preferences: PreferenceScope::Global,
        };
        grants.validate(&db, uid).await?;
        let mut q = h::Request {
            version: h::VERSION,
            operation: h::Operation::AppendUser as i32,
            chat: "a".into(),
            message_id: "m".into(),
            body: "first".into(),
            ..Default::default()
        };
        assert_eq!(
            dispatch_history(&mut db, uid, &grants, q.clone())
                .await
                .code,
            h::Code::Ok as i32
        );
        q.chat = "b".into();
        q.body = "second".into();
        assert_eq!(
            dispatch_history(&mut db, uid, &grants, q.clone())
                .await
                .code,
            h::Code::Ok as i32
        );
        q.chat = "hidden".into();
        assert_eq!(
            dispatch_history(&mut db, uid, &grants, q).await.code,
            h::Code::Unavailable as i32
        );
        assert!(db.read_messages(uid, &hidden, 0, 4).await?.is_empty());
        assert_eq!(db.read_messages(uid, &a, 0, 4).await?[0].body, "first");
        assert_eq!(db.read_messages(uid, &b, 0, 4).await?[0].body, "second");
        let q = h::Request {
            version: h::VERSION,
            operation: h::Operation::Describe as i32,
            chat: "a".into(),
            ..Default::default()
        };
        assert_eq!(
            dispatch_history(&mut db, uid, &grants, q).await.code,
            h::Code::Unavailable as i32
        );
        db.close().await;
        Ok(())
    }
    #[tokio::test]
    async fn combined_host_serves_both_sockets_under_one_lease()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
        let mut db = Instance::initialize(dir.path()).await?;
        let uid = linux::local_uid()?;
        db.bind_local_owner(uid, &OwnerId::parse("owner")?).await?;
        let chat = ConversationId::parse("chat")?;
        db.create_conversation(uid, &chat, 1).await?;
        let grants = Grants {
            chats: vec![chat],
            chat_admin: false,
            preferences: PreferenceScope::Global,
        };
        grants.validate(&db, uid).await?;
        let endpoints = Endpoints::bind(dir.path())?;
        let hq = h::Request {
            version: h::VERSION,
            operation: h::Operation::AppendUser as i32,
            chat: "chat".into(),
            message_id: "m".into(),
            body: "hello".into(),
            ..Default::default()
        };
        let pq = p::Request {
            version: p::VERSION,
            operation: p::Operation::Set as i32,
            scope: Some(p::Scope {
                kind: "global".into(),
                id: "global".into(),
            }),
            key: "theme".into(),
            value: Some("dark".into()),
            expected: Some(p::Snapshot { resolved: None }),
            confirm: true,
        };
        let server = async {
            for _ in 0..2 {
                let accepted = endpoints.accept().await;
                handle(&mut db, &grants, accepted).await?;
            }
            Ok::<(), ControlError>(())
        };
        let clients = async {
            tokio::join!(
                linux::history_request(dir.path(), hq),
                linux::preferences_request(dir.path(), pq)
            )
        };
        let (served, (hr, pr)) = tokio::join!(server, clients);
        served?;
        assert_eq!(hr?.code, h::Code::Ok as i32);
        assert_eq!(pr?.code, p::Code::Ok as i32);
        assert!(
            db.resolve_owner_preference(
                uid,
                &PreferenceScope::Global,
                ai_persistence::SettingKey::Theme
            )
            .await?
            .is_some()
        );
        assert_eq!(
            db.read_messages(uid, &grants.chats[0], 0, 4).await?.len(),
            1
        );
        // No endpoint may survive releasing this host's lease.
        drop(endpoints);
        assert!(!dir.path().join(linux::HISTORY_SOCKET_NAME).exists());
        assert!(!dir.path().join(linux::PREFERENCES_SOCKET_NAME).exists());
        // A preexisting socket blocks combined startup and rolls back only its own first bind.
        let occupied = linux::Listener::bind_preferences(dir.path())?;
        assert!(Endpoints::bind(dir.path()).is_err());
        assert!(!dir.path().join(linux::HISTORY_SOCKET_NAME).exists());
        assert!(dir.path().join(linux::PREFERENCES_SOCKET_NAME).exists());
        drop(occupied);
        db.close().await;
        Ok(())
    }
}
