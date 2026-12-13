//! One-scope, typed non-secret appearance preferences. No generic settings or credentials.
use crate::control::ControlError;
use ai_domain::{ProjectId, SessionId, WorkspaceId};
use prost::Message;
pub const VERSION: u32 = 1;
#[derive(Clone, Copy, Debug, PartialEq, Eq, prost::Enumeration)]
#[repr(i32)]
pub enum Operation {
    Unknown = 0,
    Read = 1,
    Set = 2,
    Clear = 3,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, prost::Enumeration)]
#[repr(i32)]
pub enum Code {
    Unknown = 0,
    Ok = 1,
    Unavailable = 2,
}
#[derive(Clone, PartialEq, Message)]
pub struct Scope {
    #[prost(string, tag = "1")]
    pub kind: String,
    #[prost(string, tag = "2")]
    pub id: String,
}
impl Scope {
    pub fn valid(&self) -> bool {
        match self.kind.as_str() {
            "global" => self.id == "global",
            "workspace" => WorkspaceId::parse(&self.id).is_ok(),
            "project" => ProjectId::parse(&self.id).is_ok(),
            "session" => SessionId::parse(&self.id).is_ok(),
            _ => false,
        }
    }
    fn rank(&self) -> u8 {
        match self.kind.as_str() {
            "global" => 0,
            "workspace" => 1,
            "project" => 2,
            "session" => 3,
            _ => 255,
        }
    }
}
#[derive(Clone, PartialEq, Message)]
pub struct Resolved {
    #[prost(string, tag = "1")]
    pub value: String,
    #[prost(message, optional, tag = "2")]
    pub source: Option<Scope>,
}
#[derive(Clone, PartialEq, Message)]
pub struct Snapshot {
    #[prost(message, optional, tag = "1")]
    pub resolved: Option<Resolved>,
}
#[derive(Clone, PartialEq, Message)]
pub struct Request {
    #[prost(uint32, tag = "1")]
    pub version: u32,
    #[prost(enumeration = "Operation", tag = "2")]
    pub operation: i32,
    #[prost(message, optional, tag = "3")]
    pub scope: Option<Scope>,
    #[prost(string, tag = "4")]
    pub key: String,
    #[prost(string, optional, tag = "5")]
    pub value: Option<String>,
    #[prost(message, optional, tag = "6")]
    pub expected: Option<Snapshot>,
    #[prost(bool, tag = "7")]
    pub confirm: bool,
}
#[derive(Clone, PartialEq, Message)]
pub struct Reply {
    #[prost(uint32, tag = "1")]
    pub version: u32,
    #[prost(enumeration = "Operation", tag = "2")]
    pub operation: i32,
    #[prost(message, optional, tag = "3")]
    pub scope: Option<Scope>,
    #[prost(string, tag = "4")]
    pub key: String,
    #[prost(enumeration = "Code", tag = "5")]
    pub code: i32,
    #[prost(message, optional, tag = "6")]
    pub snapshot: Option<Snapshot>,
}
pub fn valid_value(key: &str, value: &str) -> bool {
    matches!(
        (key, value),
        ("theme", "system" | "light" | "dark") | ("language", "en" | "es")
    )
}
fn valid_snapshot(s: &Snapshot, scope: &Scope, key: &str) -> bool {
    s.resolved.as_ref().is_none_or(|r| {
        valid_value(key, &r.value)
            && r.source
                .as_ref()
                .is_some_and(|p| p.valid() && (p.rank() < scope.rank() || p == scope))
    })
}
pub fn validate_request(r: &Request) -> Result<Operation, ControlError> {
    if r.version != VERSION {
        return Err(ControlError::Incompatible);
    }
    let scope = r
        .scope
        .as_ref()
        .filter(|s| s.valid())
        .ok_or(ControlError::Invalid)?;
    if !matches!(r.key.as_str(), "theme" | "language") {
        return Err(ControlError::Invalid);
    }
    let op = Operation::try_from(r.operation).map_err(|_| ControlError::Unsupported)?;
    match op {
        Operation::Read if r.value.is_none() && r.expected.is_none() && !r.confirm => Ok(op),
        Operation::Set | Operation::Clear
            if r.confirm
                && r.expected
                    .as_ref()
                    .is_some_and(|s| valid_snapshot(s, scope, &r.key)) =>
        {
            if (op == Operation::Set && r.value.as_deref().is_some_and(|v| valid_value(&r.key, v)))
                || (op == Operation::Clear && r.value.is_none())
            {
                Ok(op)
            } else {
                Err(ControlError::Invalid)
            }
        }
        _ => Err(ControlError::Invalid),
    }
}
pub fn validate_reply(q: &Request, r: &Reply) -> Result<(), ControlError> {
    let op = validate_request(q)?;
    if r.version != VERSION || r.operation != q.operation || r.scope != q.scope || r.key != q.key {
        return Err(ControlError::Invalid);
    }
    if r.code == Code::Unavailable as i32 && r.snapshot.is_none() {
        return Ok(());
    }
    if r.code != Code::Ok as i32 {
        return Err(ControlError::Invalid);
    }
    let scope = q.scope.as_ref().ok_or(ControlError::Invalid)?;
    let snapshot = r
        .snapshot
        .as_ref()
        .filter(|s| valid_snapshot(s, scope, &q.key))
        .ok_or(ControlError::Invalid)?;
    match op {
        Operation::Read => Ok(()),
        Operation::Set
            if snapshot.resolved.as_ref().is_some_and(|v| {
                Some(&v.value) == q.value.as_ref() && v.source.as_ref() == Some(scope)
            }) =>
        {
            Ok(())
        }
        Operation::Clear
            if snapshot
                .resolved
                .as_ref()
                .is_none_or(|v| v.source.as_ref() != Some(scope)) =>
        {
            Ok(())
        }
        _ => Err(ControlError::Invalid),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preference_wire_fences_scope_and_confirmation() {
        let scope = Scope {
            kind: "workspace".into(),
            id: "w".into(),
        };
        let mut q = Request {
            version: VERSION,
            operation: Operation::Set as i32,
            scope: Some(scope.clone()),
            key: "theme".into(),
            value: Some("dark".into()),
            expected: Some(Snapshot { resolved: None }),
            confirm: false,
        };
        assert!(validate_request(&q).is_err());
        q.confirm = true;
        assert!(validate_request(&q).is_ok());
        let mut r = Reply {
            version: VERSION,
            operation: q.operation,
            scope: q.scope.clone(),
            key: q.key.clone(),
            code: Code::Ok as i32,
            snapshot: Some(Snapshot {
                resolved: Some(Resolved {
                    value: "dark".into(),
                    source: Some(scope),
                }),
            }),
        };
        assert!(validate_reply(&q, &r).is_ok());
        r.scope = Some(Scope {
            kind: "workspace".into(),
            id: "other".into(),
        });
        assert!(validate_reply(&q, &r).is_err());
        q.value = Some("es".into());
        assert!(validate_request(&q).is_err());
    }
}
