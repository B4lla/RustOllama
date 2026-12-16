//! Version 2 reservation encoding. Hex is transport encoding, NOT encryption.
//! The private journal contains reviewed path/account metadata, never tokens,
//! native session IDs, prompts, transcript or configuration contents.
use super::{Error, LocalSession, Review};
use crate::claude::manual::{Target, Verified};
use crate::{AccountKey, AccountSnapshot, AccountState, Billing, Scope};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::PathBuf;

pub(super) const MAGIC: &[u8] = b"rust-ai-claude-reservation-v2\n";
pub(super) const MAX_BYTES: usize = 96 * 1024;
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Wire {
    version: u8,
    epoch: String,
    attempt: String,
    serial: u64,
    expires: u64,
    owner: String,
    provider: String,
    account: String,
    workspace: String,
    project: Option<String>,
    conversation: String,
    account_expiry: u64,
    executable: String,
    cwd: String,
    release: String,
    binary_hash: [u8; 32],
    config_hash: [u8; 32],
    official: String,
    permitted: String,
    no_extra: String,
    config_review: String,
    workspace_review: String,
    observed: u64,
    valid_until: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    local_session: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    local_account_epoch: Option<u64>,
}
impl Wire {
    fn from_review(r: &Review) -> Result<Self, Error> {
        let v = &r.verified;
        let a = &v.account;
        // Only historically valid subscription admission snapshots are
        // persisted. Expiry is checked at historical observation, not now.
        v.check(v.observed_at_ms).map_err(|_| Error::Correlation)?;
        if r.serial == 0
            || r.expires_at_ms <= v.observed_at_ms
            || r.expires_at_ms > v.valid_until_ms
        {
            return Err(Error::Correlation);
        }
        Ok(Self {
            version: 2,
            epoch: r.epoch.as_str().into(),
            attempt: r.attempt.as_str().into(),
            serial: r.serial,
            expires: r.expires_at_ms,
            owner: a.key.owner.as_str().into(),
            provider: a.key.provider.as_str().into(),
            account: a.key.account.as_str().into(),
            workspace: a.scope.workspace.as_str().into(),
            project: a.scope.project.as_ref().map(|p| p.as_str().into()),
            conversation: a.scope.conversation.as_str().into(),
            account_expiry: a.valid_until_ms,
            executable: v.target.executable().to_str().ok_or(Error::Path)?.into(),
            cwd: v.target.workspace().to_str().ok_or(Error::Path)?.into(),
            release: v.target.release().into(),
            binary_hash: v.target.executable_sha256,
            config_hash: v.target.effective_config_sha256,
            official: v.official_binary.as_str().into(),
            permitted: v.permitted_interactive_use.as_str().into(),
            no_extra: v.subscription_no_extra_charge.as_str().into(),
            config_review: v.effective_config_review.as_str().into(),
            workspace_review: v.workspace_review.as_str().into(),
            observed: v.observed_at_ms,
            valid_until: v.valid_until_ms,
            local_session: None,
            local_account_epoch: None,
        })
    }
    fn into_review(self) -> Result<(Review, Option<LocalSession>), Error> {
        let local = match (
            self.version,
            self.local_session.as_deref(),
            self.local_account_epoch,
        ) {
            (2, None, None) => None,
            (3, Some(id), Some(1)) => Some(LocalSession {
                session: ai_domain::SessionId::parse(id).map_err(|_| Error::Corrupt)?,
                account_epoch: 1,
            }),
            _ => return Err(Error::Corrupt),
        };
        fn id<K>(s: &str) -> Result<ai_domain::Id<K>, Error> {
            ai_domain::Id::parse(s).map_err(|_| Error::Corrupt)
        }
        let owner: ai_domain::OwnerId = id(&self.owner)?;
        let account = AccountSnapshot {
            key: AccountKey {
                owner: owner.clone(),
                provider: id(&self.provider)?,
                account: id(&self.account)?,
            },
            scope: Scope {
                owner,
                workspace: id(&self.workspace)?,
                project: self.project.as_deref().map(id).transpose()?,
                conversation: id(&self.conversation)?,
            },
            state: AccountState::Active,
            billing: Billing::Subscription,
            valid_until_ms: self.account_expiry,
        };
        let target = Target::new(
            PathBuf::from(self.executable),
            PathBuf::from(self.cwd),
            self.release,
            self.binary_hash,
            self.config_hash,
        )
        .map_err(|_| Error::Corrupt)?;
        let review = Review {
            epoch: id(&self.epoch)?,
            attempt: id(&self.attempt)?,
            serial: self.serial,
            expires_at_ms: self.expires,
            verified: Verified {
                target,
                account,
                official_binary: id(&self.official)?,
                permitted_interactive_use: id(&self.permitted)?,
                subscription_no_extra_charge: id(&self.no_extra)?,
                effective_config_review: id(&self.config_review)?,
                workspace_review: id(&self.workspace_review)?,
                observed_at_ms: self.observed,
                valid_until_ms: self.valid_until,
            },
        };
        Self::from_review(&review).map_err(|_| Error::Corrupt)?;
        if local.is_some() && review.verified.account.scope.project.is_none() {
            return Err(Error::Corrupt);
        }
        Ok((review, local))
    }
}
fn hex(out: &mut Vec<u8>, bytes: &[u8]) {
    const HEX: &[u8] = b"0123456789abcdef";
    for b in bytes {
        out.push(HEX[(b >> 4) as usize]);
        out.push(HEX[(b & 15) as usize]);
    }
}
fn unhex(bytes: &[u8]) -> Result<Vec<u8>, Error> {
    fn digit(b: u8) -> Result<u8, Error> {
        match b {
            b'0'..=b'9' => Ok(b - b'0'),
            b'a'..=b'f' => Ok(b - b'a' + 10),
            _ => Err(Error::Corrupt),
        }
    }
    if bytes.len() % 2 != 0 {
        return Err(Error::Corrupt);
    }
    bytes
        .chunks_exact(2)
        .map(|p| Ok((digit(p[0])? << 4) | digit(p[1])?))
        .collect()
}
pub(super) fn encode(review: &Review) -> Result<Vec<u8>, Error> {
    encode_bound(review, None)
}
pub(super) fn encode_bound(
    review: &Review,
    local: Option<&LocalSession>,
) -> Result<Vec<u8>, Error> {
    let mut wire = Wire::from_review(review)?;
    if let Some(local) = local {
        if local.account_epoch != 1 || review.verified.account.scope.project.is_none() {
            return Err(Error::Correlation);
        }
        wire.version = 3;
        wire.local_session = Some(local.session.as_str().into());
        wire.local_account_epoch = Some(local.account_epoch);
    }
    let payload = serde_json::to_vec(&wire).map_err(|_| Error::Corrupt)?;
    let digest = Sha256::digest(&payload);
    let mut out = MAGIC.to_vec();
    hex(&mut out, &digest);
    out.push(b'\n');
    hex(&mut out, &payload);
    out.push(b'\n');
    if out.len() > MAX_BYTES {
        return Err(Error::Corrupt);
    }
    Ok(out)
}
pub(super) fn decode(bytes: &[u8]) -> Result<Review, Error> {
    Ok(decode_bound(bytes)?.0)
}
pub(super) fn decode_bound(bytes: &[u8]) -> Result<(Review, Option<LocalSession>), Error> {
    if bytes.len() > MAX_BYTES || !bytes.starts_with(MAGIC) {
        return Err(Error::Corrupt);
    }
    let body = &bytes[MAGIC.len()..];
    if body.len() < 67 || body[64] != b'\n' || body.last() != Some(&b'\n') {
        return Err(Error::Corrupt);
    }
    let expected = unhex(&body[..64])?;
    let payload = unhex(&body[65..body.len() - 1])?;
    let actual = Sha256::digest(&payload);
    if expected.as_slice() != &actual[..] {
        return Err(Error::Corrupt);
    }
    let wire: Wire = serde_json::from_slice(&payload).map_err(|_| Error::Corrupt)?;
    let (review, local) = wire.into_review()?;
    // Canonical encoding rejects alternate syntax, duplicate/unknown fields,
    // extra whitespace and noncanonical identifiers.
    if encode_bound(&review, local.as_ref()).map_err(|_| Error::Corrupt)? != bytes {
        return Err(Error::Corrupt);
    }
    Ok((review, local))
}
