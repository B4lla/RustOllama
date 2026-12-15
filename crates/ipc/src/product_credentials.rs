//! Read-only product credential status and account inventory.
//! No activation, login, secret, credential locator or recovery approval.
use crate::control::ControlError;
use ai_domain::JobId;
pub const VERSION: u32 = 1;
pub const PAGE_LIMIT: u32 = 8;
#[derive(Clone, Copy, Debug, PartialEq, Eq, prost::Enumeration)]
#[repr(i32)]
pub enum Operation {
    Unknown = 0,
    Status = 1,
    Accounts = 2,
    /// Latest epoch per account, compatible with the PR32 catalogue.
    CurrentAccounts = 3,
    /// Exact historical account lookup, never activation.
    Account = 4,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, prost::Enumeration)]
#[repr(i32)]
pub enum State {
    Unknown = 0,
    Suspended = 1,
    Recovery = 2,
    Unavailable = 3,
    /// Broker available with no held dispatch; not provider login proof.
    Ready = 4,
}
#[derive(Clone, PartialEq, prost::Message)]
pub struct Request {
    #[prost(uint32, tag = "1")]
    pub version: u32,
    #[prost(uint64, tag = "2")]
    pub sequence: u64,
    #[prost(enumeration = "Operation", tag = "3")]
    pub operation: i32,
    /// Keyset cursor for Accounts; exact account ID for Account.
    #[prost(string, tag = "4")]
    pub after_id: String,
    #[prost(uint64, tag = "5")]
    pub after_epoch: u64,
}
#[derive(Clone, PartialEq, prost::Message)]
pub struct Account {
    #[prost(string, tag = "1")]
    pub id: String,
    #[prost(uint64, tag = "2")]
    pub epoch: u64,
    #[prost(string, tag = "3")]
    pub provider: String,
    #[prost(string, tag = "4")]
    pub billing: String,
    #[prost(uint64, tag = "5")]
    pub bound_ms: u64,
    #[prost(uint64, optional, tag = "6")]
    pub revoked_ms: Option<u64>,
}
#[derive(Clone, PartialEq, prost::Message)]
pub struct Reply {
    #[prost(uint32, tag = "1")]
    pub version: u32,
    #[prost(uint64, tag = "2")]
    pub sequence: u64,
    #[prost(enumeration = "State", tag = "3")]
    pub state: i32,
    #[prost(message, repeated, tag = "4")]
    pub accounts: Vec<Account>,
    #[prost(bool, tag = "5")]
    pub more: bool,
}
fn valid_id(id: &str) -> bool {
    JobId::parse(id).is_ok()
}
pub fn validate_request(r: &Request) -> Result<Operation, ControlError> {
    if r.version != VERSION || r.sequence == 0 {
        return Err(ControlError::Invalid);
    }
    let op = Operation::try_from(r.operation).map_err(|_| ControlError::Unsupported)?;
    let empty = r.after_id.is_empty() && r.after_epoch == 0;
    match op {
        Operation::Status if empty => Ok(op),
        Operation::Accounts if empty || (valid_id(&r.after_id) && r.after_epoch > 0) => Ok(op),
        Operation::CurrentAccounts if empty || (valid_id(&r.after_id) && r.after_epoch == 0) => Ok(op),
        Operation::Account if valid_id(&r.after_id) && r.after_epoch > 0 => Ok(op),
        _ => Err(ControlError::Invalid),
    }
}
pub fn validate_reply(request: &Request, r: &Reply) -> Result<(), ControlError> {
    let op = validate_request(request)?;
    if r.version != VERSION || r.sequence != request.sequence {
        return Err(ControlError::Invalid);
    }
    let state = State::try_from(r.state).map_err(|_| ControlError::Invalid)?;
    if state == State::Unknown
        || r.accounts.len() > PAGE_LIMIT as usize
        || (r.more && r.accounts.len() != PAGE_LIMIT as usize)
        || ((state == State::Unavailable || op == Operation::Status)
            && (!r.accounts.is_empty() || r.more))
    {
        return Err(ControlError::Invalid);
    }
    if op == Operation::Account && (r.more || r.accounts.len() > 1) {
        return Err(ControlError::Invalid);
    }
    let mut previous = (request.after_id.as_str(), request.after_epoch);
    for a in &r.accounts {
        if !valid_id(&a.id)
            || a.epoch == 0
            || if op == Operation::Account {
                a.id != request.after_id || a.epoch != request.after_epoch
            } else if op == Operation::CurrentAccounts {
                a.id.as_str() <= previous.0
            } else {
                (a.id.as_str(), a.epoch) <= previous
            }
            || !matches!(a.provider.as_str(), "codex" | "claude" | "local" | "other")
            || !matches!(a.billing.as_str(), "subscription" | "local" | "api")
            || a.revoked_ms.is_some_and(|at| at < a.bound_ms)
        {
            return Err(ControlError::Invalid);
        }
        previous = (a.id.as_str(), a.epoch);
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn current_catalogue_is_compatible_and_rejects_duplicate_ids() {
        let q = Request { version: VERSION, sequence: 1, operation: 3, ..Default::default() };
        assert_eq!(validate_request(&q).ok(), Some(Operation::CurrentAccounts));
        let old_exact = Request { after_id: "a".into(), after_epoch: 2, ..q.clone() };
        assert!(validate_request(&old_exact).is_err());
        let row = Account { id: "a".into(), epoch: 2, provider: "codex".into(), billing: "subscription".into(), bound_ms: 10, revoked_ms: None };
        let mut r = Reply { version: VERSION, sequence: 1, state: State::Ready as i32, accounts: vec![row.clone()], more: false };
        assert!(validate_reply(&q, &r).is_ok());
        r.accounts.push(Account { epoch: 3, ..row });
        assert!(validate_reply(&q, &r).is_err());
    }
    #[test]
    fn ready_inventory_remains_metadata_only() {
        let q = Request { version: VERSION, sequence: 1, operation: Operation::Status as i32, ..Default::default() };
        let mut r = Reply { version: VERSION, sequence: 1, state: State::Ready as i32, ..Default::default() };
        assert!(validate_reply(&q, &r).is_ok());
        r.more = true;
        assert!(validate_reply(&q, &r).is_err());
    }
    #[test]
    fn exact_lookup_cannot_return_another_account_or_epoch() {
        let q = Request {
            version: VERSION, sequence: 1, operation: Operation::Account as i32,
            after_id: "a".into(), after_epoch: 2,
        };
        let row = Account {
            id: "a".into(), epoch: 2, provider: "codex".into(),
            billing: "subscription".into(), bound_ms: 10, revoked_ms: None,
        };
        let mut r = Reply {
            version: VERSION, sequence: 1, state: State::Suspended as i32,
            accounts: vec![row.clone()], more: false,
        };
        assert!(validate_reply(&q, &r).is_ok());
        r.accounts[0].epoch = 3;
        assert!(validate_reply(&q, &r).is_err());
        r.accounts[0] = row.clone();
        r.accounts[0].id = "b".into();
        assert!(validate_reply(&q, &r).is_err());
        r.accounts[0] = row.clone();
        r.accounts.push(row);
        assert!(validate_reply(&q, &r).is_err());
        r.accounts.clear();
        assert!(validate_reply(&q, &r).is_ok());
        let missing = Request { after_epoch: 0, ..q };
        assert!(validate_request(&missing).is_err());
    }
    #[test]
    fn refuses_uncorrelated_or_nonmonotonic_pages() {
        let q = Request {
            version: VERSION,
            sequence: 1,
            operation: Operation::Accounts as i32,
            after_id: "a".into(),
            after_epoch: 1,
        };
        let row = Account {
            id: "a".into(),
            epoch: 2,
            provider: "codex".into(),
            billing: "subscription".into(),
            bound_ms: 10,
            revoked_ms: None,
        };
        let mut r = Reply {
            version: VERSION,
            sequence: 1,
            state: State::Suspended as i32,
            accounts: vec![row.clone()],
            more: false,
        };
        assert!(validate_reply(&q, &r).is_ok());
        r.accounts.push(row);
        assert!(validate_reply(&q, &r).is_err());
        r.accounts.pop();
        r.more = true;
        assert!(validate_reply(&q, &r).is_err());
        r.more = false;
        r.sequence = 2;
        assert!(validate_reply(&q, &r).is_err());
    }
}
