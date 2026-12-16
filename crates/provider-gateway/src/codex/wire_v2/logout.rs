//! Pinned Codex-only logout sequence. The ACK is not proof of logout.
//! No token access, arbitrary RPC, account switch or automatic retry.
use super::{Decoder, auth::AccountView, body, checked_id};
use crate::lifecycle::Digest;
use crate::{
    AccountKey,
    codex::{self, Incoming},
};
use ai_domain::EvidenceId;
use serde::Deserialize;
use serde_json::{Value, json};

const MAX_TTL_MS: u64 = 60_000;
const MAX_FRAMES: usize = 64;

#[derive(Clone)]
pub struct Review {
    pub account: AccountKey,
    pub generation: u64,
    pub profile: Digest,
    pub release: Digest,
    pub schema: Digest,
    pub policy: Digest,
    pub identity: Digest,
    pub observed_ms: u64,
    pub expires_ms: u64,
    pub evidence: EvidenceId,
    pub confirmed: bool,
}
impl Review {
    pub(crate) fn valid_at(&self, now: u64) -> bool {
        self.confirmed
            && self.account.provider.as_str() == "codex"
            && self.generation > 0
            && self.generation < u64::MAX
            && [
                self.profile,
                self.release,
                self.schema,
                self.policy,
                self.identity,
            ]
            .into_iter()
            .all(|d| d != [0; 32])
            && self.observed_ms <= now
            && now < self.expires_ms
            && self.expires_ms.saturating_sub(self.observed_ms) <= MAX_TTL_MS
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Review,
    State,
    Decode,
    Correlation,
    Limit,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Initial,
    Reading,
    Confirmed,
    LoggingOut,
    Ack,
    Checking,
    SignedOut,
    Uncertain,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AccountResponse {
    account: Option<Account>,
    user_id: Option<String>,
    requires_openai_auth: bool,
}
#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
enum Account {
    #[serde(rename_all = "camelCase")]
    Chatgpt {
        email: Option<String>,
        plan_type: String,
        workspace_name: Option<String>,
    },
    ApiKey,
    AmazonBedrock,
    Gcp,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Updated {
    auth_mode: Option<String>,
    plan_type: Option<String>,
    reason: Option<String>,
}
#[derive(Deserialize)]
struct Notice {
    method: String,
}

pub(crate) struct Sequence {
    phase: Phase,
    frames: usize,
}
impl Sequence {
    pub(crate) fn new(review: &Review, decoder: &Decoder, now: u64) -> Result<Self, Error> {
        if !review.valid_at(now) || decoder.release() != review.release {
            return Err(Error::Review);
        }
        Ok(Self {
            phase: Phase::Initial,
            frames: 0,
        })
    }
    pub(crate) fn phase(&self) -> Phase {
        self.phase
    }
    pub(crate) fn next(&mut self) -> Result<Vec<u8>, Error> {
        let (value, phase) = match self.phase {
            Phase::Initial => (
                json!({"id":2,"method":"account/read","params":{"refreshToken":false}}),
                Phase::Reading,
            ),
            Phase::Confirmed => (json!({"id":3,"method":"account/logout"}), Phase::LoggingOut),
            Phase::Ack => (
                json!({"id":4,"method":"account/read","params":{"refreshToken":false}}),
                Phase::Checking,
            ),
            _ => return Err(Error::State),
        };
        let mut frame = serde_json::to_vec(&value).map_err(|_| Error::Decode)?;
        frame.push(b'\n');
        self.phase = phase; // consume before I/O, never replay a partial write
        Ok(frame)
    }
    pub(crate) fn receive(
        &mut self,
        line: &str,
        verify: impl FnOnce(AccountView<'_>) -> bool,
    ) -> Result<(), Error> {
        if self.phase == Phase::Uncertain {
            return Err(Error::State);
        }
        if self.frames >= MAX_FRAMES {
            self.phase = Phase::Uncertain;
            return Err(Error::Limit);
        }
        self.frames += 1;
        let result = self.receive_inner(line, verify);
        if result.is_err() {
            self.phase = Phase::Uncertain;
        }
        result
    }
    fn receive_inner(
        &mut self,
        line: &str,
        verify: impl FnOnce(AccountView<'_>) -> bool,
    ) -> Result<(), Error> {
        match (
            self.phase,
            codex::classify_line(line.as_bytes()).map_err(|_| Error::Decode)?,
        ) {
            (Phase::Reading, Incoming::Success(2)) => {
                let a: AccountResponse = body(line, false).map_err(|_| Error::Decode)?;
                let Some(Account::Chatgpt {
                    email,
                    plan_type,
                    workspace_name,
                }) = a.account
                else {
                    return Err(Error::Review);
                };
                let user_id = a.user_id.as_deref().ok_or(Error::Review)?;
                checked_id(user_id).map_err(|_| Error::Decode)?;
                checked_id(&plan_type).map_err(|_| Error::Decode)?;
                if !a.requires_openai_auth
                    || plan_type == "unknown"
                    || !verify(AccountView {
                        user_id,
                        email: email.as_deref(),
                        plan_type: &plan_type,
                        workspace_name: workspace_name.as_deref(),
                    })
                {
                    return Err(Error::Review);
                }
                self.phase = Phase::Confirmed;
            }
            (Phase::LoggingOut, Incoming::Success(3)) => {
                let value: Value = body(line, false).map_err(|_| Error::Decode)?;
                if !value.as_object().is_some_and(|o| o.is_empty()) {
                    return Err(Error::Decode);
                }
                self.phase = Phase::Ack;
            }
            (Phase::Checking, Incoming::Success(4)) => {
                let a: AccountResponse = body(line, false).map_err(|_| Error::Decode)?;
                if !a.requires_openai_auth || a.account.is_some() || a.user_id.is_some() {
                    return Err(Error::Review);
                }
                self.phase = Phase::SignedOut;
            }
            (phase, Incoming::Notification(_)) => {
                let n: Notice = serde_json::from_str(line).map_err(|_| Error::Decode)?;
                if n.method != "account/updated" {
                    return Err(Error::Correlation);
                }
                let u: Updated = body(line, true).map_err(|_| Error::Decode)?;
                let before = matches!(phase, Phase::Reading | Phase::Confirmed);
                let after = matches!(
                    phase,
                    Phase::LoggingOut | Phase::Ack | Phase::Checking | Phase::SignedOut
                );
                // Only expected snapshots, never identity or proof of logout.
                if before {
                    if u.auth_mode.as_deref() != Some("chatgpt")
                        || u.plan_type.as_deref().is_none_or(|p| p == "unknown")
                        || u.reason.as_deref() != Some("workspaceRoutingReady")
                    {
                        return Err(Error::Review);
                    }
                } else if !after
                    || u.auth_mode.is_some()
                    || u.plan_type.is_some()
                    || u.reason.is_some()
                {
                    return Err(Error::Review);
                }
            }
            _ => return Err(Error::Correlation),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    fn seq() -> Sequence {
        Sequence {
            phase: Phase::Initial,
            frames: 0,
        }
    }
    const ACCOUNT: &str = r#"{"id":2,"result":{"account":{"type":"chatgpt","email":null,"planType":"plus"},"userId":"user","requiresOpenaiAuth":true}}"#;
    const ACK: &str = r#"{"id":3,"result":{}}"#;
    const EMPTY: &str =
        r#"{"id":4,"result":{"account":null,"userId":null,"requiresOpenaiAuth":true}}"#;
    #[test]
    fn logout_has_no_params_and_requires_post_ack_readback() {
        let mut s = seq();
        s.next().unwrap();
        s.receive(ACCOUNT, |a| a.user_id == "user").unwrap();
        let request: Value = serde_json::from_slice(&s.next().unwrap()).unwrap();
        assert_eq!(request, json!({"id":3,"method":"account/logout"}));
        s.receive(ACK, |_| false).unwrap();
        assert_eq!(s.phase(), Phase::Ack);
        s.receive(
            r#"{"method":"account/updated","params":{"authMode":null,"planType":null}}"#,
            |_| false,
        )
        .unwrap();
        assert_eq!(s.phase(), Phase::Ack);
        s.next().unwrap();
        s.receive(EMPTY, |_| false).unwrap();
        assert_eq!(s.phase(), Phase::SignedOut);
        assert!(s.next().is_err());
    }
    #[test]
    fn wrong_identity_cannot_send_logout() {
        let mut s = seq();
        s.next().unwrap();
        assert!(s.receive(ACCOUNT, |_| false).is_err());
        assert_eq!(s.phase(), Phase::Uncertain);
        assert!(s.next().is_err());
    }
    #[test]
    fn foreign_ack_and_nonempty_account_fail_closed() {
        let mut s = seq();
        s.next().unwrap();
        s.receive(ACCOUNT, |_| true).unwrap();
        s.next().unwrap();
        assert!(s.receive(r#"{"id":9,"result":{}}"#, |_| false).is_err());
        assert!(s.next().is_err());
        let mut s = seq();
        s.next().unwrap();
        s.receive(ACCOUNT, |_| true).unwrap();
        s.next().unwrap();
        s.receive(ACK, |_| false).unwrap();
        s.next().unwrap();
        assert!(
            s.receive(&ACCOUNT.replace("\"id\":2", "\"id\":4"), |_| false)
                .is_err()
        );
        assert_eq!(s.phase(), Phase::Uncertain);
    }
    #[test]
    fn notification_never_proves_logout_or_accepts_new_identity() {
        let mut s = seq();
        s.next().unwrap();
        s.receive(ACCOUNT, |_| true).unwrap();
        s.next().unwrap();
        assert!(
            s.receive(
                r#"{"method":"account/updated","params":{"authMode":"chatgpt","planType":"plus"}}"#,
                |_| false
            )
            .is_err()
        );
        assert_eq!(s.phase(), Phase::Uncertain);
    }
}
