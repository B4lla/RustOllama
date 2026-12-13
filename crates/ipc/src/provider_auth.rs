//! Bounded local provider authentication *intent* protocol. The wire never
//! carries credentials, browser URLs, host evidence, paths or approval flags.
//! Accepted intents are not authorization and do not execute an effect.
use crate::control::ControlError;
use ai_domain::JobId;
pub const VERSION: u32 = 1;
#[derive(Clone, Copy, Debug, PartialEq, Eq, prost::Enumeration)]
#[repr(i32)]
pub enum Operation {
    Unknown = 0,
    Status = 1,
    Propose = 2,
    Withdraw = 3,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, prost::Enumeration)]
#[repr(i32)]
pub enum Step {
    Unknown = 0,
    Initialize = 1,
    CheckAccount = 2,
    StartLogin = 3,
    OpenBrowser = 4,
    Poll = 5,
    Cancel = 6,
    FinishNative = 7,
    PublishAccount = 8,
    Abort = 9,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, prost::Enumeration)]
#[repr(i32)]
pub enum Phase {
    Unknown = 0,
    Fresh = 1,
    CheckingEmpty = 2,
    Empty = 3,
    Starting = 4,
    BrowserReady = 5,
    AwaitingLogin = 6,
    LoginSucceeded = 7,
    CheckingAccount = 8,
    Verified = 9,
    Cancelling = 10,
    Reconcile = 11,
    Activated = 12,
    Published = 13,
    Aborted = 14,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, prost::Enumeration)]
#[repr(i32)]
pub enum Code {
    Unknown = 0,
    Ok = 1,
    Unavailable = 2,
}
#[derive(Clone, PartialEq, prost::Message)]
pub struct Request {
    #[prost(uint32, tag = "1")]
    pub version: u32,
    #[prost(uint64, tag = "2")]
    pub sequence: u64,
    #[prost(enumeration = "Operation", tag = "3")]
    pub operation: i32,
    #[prost(string, tag = "4")]
    pub attempt: String,
    #[prost(uint64, tag = "5")]
    pub revision: u64,
    #[prost(enumeration = "Step", tag = "6")]
    pub step: i32,
}
#[derive(Clone, PartialEq, prost::Message)]
pub struct Reply {
    #[prost(uint32, tag = "1")]
    pub version: u32,
    #[prost(uint64, tag = "2")]
    pub sequence: u64,
    #[prost(enumeration = "Code", tag = "3")]
    pub code: i32,
    #[prost(string, tag = "4")]
    pub attempt: String,
    #[prost(uint64, tag = "5")]
    pub revision: u64,
    #[prost(enumeration = "Phase", tag = "6")]
    pub phase: i32,
    #[prost(enumeration = "Step", repeated, tag = "7")]
    pub allowed: Vec<i32>,
    #[prost(enumeration = "Step", tag = "8")]
    pub pending: i32,
    #[prost(string, tag = "9")]
    pub account: String,
    #[prost(uint64, tag = "10")]
    pub published_epoch: u64,
}
pub fn validate_request(r: &Request) -> Result<Operation, ControlError> {
    if r.version != VERSION || r.sequence == 0 {
        return Err(ControlError::Invalid);
    }
    let op = Operation::try_from(r.operation).map_err(|_| ControlError::Unsupported)?;
    match op {
        Operation::Status if r.attempt.is_empty() && r.revision == 0 && r.step == 0 => Ok(op),
        Operation::Propose | Operation::Withdraw => {
            JobId::parse(&r.attempt).map_err(|_| ControlError::Invalid)?;
            if r.revision == 0 {
                return Err(ControlError::Invalid);
            }
            let step = Step::try_from(r.step).map_err(|_| ControlError::Invalid)?;
            if step == Step::Unknown {
                return Err(ControlError::Invalid);
            }
            Ok(op)
        }
        _ => Err(ControlError::Invalid),
    }
}
pub fn validate_reply(sequence: u64, r: &Reply) -> Result<(), ControlError> {
    let invalid = ControlError::Invalid;
    if r.version != VERSION || sequence == 0 || r.sequence != sequence {
        return Err(invalid);
    }
    match Code::try_from(r.code).map_err(|_| ControlError::Invalid)? {
        Code::Unavailable
            if r.attempt.is_empty()
                && r.revision == 0
                && r.phase == 0
                && r.allowed.is_empty()
                && r.pending == 0
                && r.account.is_empty()
                && r.published_epoch == 0 =>
        {
            Ok(())
        }
        Code::Ok => {
            JobId::parse(&r.attempt).map_err(|_| ControlError::Invalid)?;
            JobId::parse(&r.account).map_err(|_| ControlError::Invalid)?;
            let phase = Phase::try_from(r.phase).map_err(|_| ControlError::Invalid)?;
            if r.revision == 0
                || phase == Phase::Unknown
                || r.allowed.len() > 9
                || (phase == Phase::Published) != (r.published_epoch > 0)
            {
                return Err(ControlError::Invalid);
            }
            for (i, s) in r.allowed.iter().enumerate() {
                if Step::try_from(*s).map_err(|_| ControlError::Invalid)? == Step::Unknown
                    || r.allowed[..i].contains(s)
                {
                    return Err(ControlError::Invalid);
                }
            }
            if r.pending != 0 && (Step::try_from(r.pending).is_err() || !r.allowed.is_empty()) {
                return Err(ControlError::Invalid);
            }
            if matches!(phase, Phase::Published | Phase::Aborted)
                && (!r.allowed.is_empty() || r.pending != 0)
            {
                return Err(ControlError::Invalid);
            }
            Ok(())
        }
        _ => Err(ControlError::Invalid),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn request_shape_and_reply_correlation() {
        let mut r = Request {
            version: VERSION,
            sequence: 1,
            operation: Operation::Status as i32,
            ..Default::default()
        };
        assert!(validate_request(&r).is_ok());
        r.step = Step::OpenBrowser as i32;
        assert!(validate_request(&r).is_err());
        r.operation = Operation::Propose as i32;
        r.attempt = "attempt".into();
        r.revision = 1;
        assert!(validate_request(&r).is_ok());
        r.attempt = "/tmp/profile".into();
        assert!(validate_request(&r).is_err());
        let reply = Reply {
            version: VERSION,
            sequence: 1,
            code: Code::Unavailable as i32,
            ..Default::default()
        };
        assert!(validate_reply(1, &reply).is_ok());
        assert!(validate_reply(2, &reply).is_err());
    }
}
