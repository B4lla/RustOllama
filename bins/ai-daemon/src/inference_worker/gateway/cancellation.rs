//! Private host-to-supervisor control. No observer pipe, provider or wire
//! message can construct or receive this channel.
use super::{Handle, Session};
use std::time::Instant;
use tokio::{
    sync::{mpsc, oneshot},
    time::timeout_at,
};

/// Only the trusted host that owns an admitted worker can create a control.
/// Confirmation must come from the human-facing host, never model output.
pub struct CancelControl {
    send: mpsc::Sender<Request>,
    deadline: Instant,
    reply_by: Instant,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CancelStatus {
    Denied,
    Busy,
    TooLate,
    /// The caller could not establish whether the request took effect.
    Unconfirmed,
    /// The exact child exited and its terminal receipt was saved.
    Stopped,
    /// Physical exit was verified; receipt publication was not confirmed.
    StoppedReceiptPending,
}

pub(super) struct Request {
    pub(super) session: Session,
    pub(super) handle: Handle,
    pub(super) reply: oneshot::Sender<CancelStatus>,
}

pub(super) type Inbox = mpsc::Receiver<Request>;

pub(super) fn channel(deadline: Instant, reply_by: Instant) -> (CancelControl, Inbox) {
    let (send, inbox) = mpsc::channel(1);
    (
        CancelControl {
            send,
            deadline,
            reply_by,
        },
        inbox,
    )
}

impl CancelControl {
    /// This does not acknowledge success merely for queueing the command.
    /// Dropping the future withdraws an unadmitted request, not a stop that
    /// the supervisor has already accepted.
    pub async fn request(
        &self,
        session: &Session,
        handle: &Handle,
        user_confirmed: bool,
    ) -> CancelStatus {
        if !user_confirmed {
            return CancelStatus::Denied;
        }
        if Instant::now() >= self.deadline {
            return CancelStatus::TooLate;
        }
        let (reply, result) = oneshot::channel();
        if let Err(error) = self.send.try_send(Request {
            session: session.clone(),
            handle: handle.clone(),
            reply,
        }) {
            return match error {
                mpsc::error::TrySendError::Full(_) => CancelStatus::Busy,
                mpsc::error::TrySendError::Closed(_) => CancelStatus::TooLate,
            };
        }
        match timeout_at(self.reply_by.into(), result).await {
            Ok(Ok(status)) => status,
            _ => CancelStatus::Unconfirmed,
        }
    }
}

pub(super) async fn next(inbox: &mut Option<Inbox>) -> Request {
    if let Some(inbox) = inbox {
        if let Some(request) = inbox.recv().await {
            return request;
        }
    }
    std::future::pending().await
}

pub(super) fn close(inbox: Option<Inbox>) {
    if let Some(mut inbox) = inbox {
        inbox.close();
        while let Ok(request) = inbox.try_recv() {
            let _ = request.reply.send(CancelStatus::TooLate);
        }
    }
}
