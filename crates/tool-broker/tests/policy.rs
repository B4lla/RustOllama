use ai_domain::{ConversationId, OwnerId, WorkspaceId};
use ai_tool_broker::*;

fn request() -> Result<Request, ai_domain::ContractError> {
    Ok(Request {
        scope: Scope {
            owner: OwnerId::parse("owner")?,
            workspace: WorkspaceId::parse("workspace")?,
            project: None,
            conversation: Some(ConversationId::parse("chat")?),
        },
        action: Action::Execute,
        fingerprint: [1; 32],
    })
}
fn rule(r: &Request, decision: Decision) -> Rule {
    Rule {
        scope: r.scope.clone(),
        action: r.action,
        decision,
        fingerprint: Some(r.fingerprint),
    }
}

#[test]
fn default_deny_and_action_separation() -> Result<(), ai_domain::ContractError> {
    let mut r = request()?;
    assert_eq!(Policy::default().decide(&r), Decision::Deny);
    let p = Policy::new(vec![rule(&r, Decision::Allow)]);
    assert_eq!(p.decide(&r), Decision::Allow);
    for action in [
        Action::Network,
        Action::Credential,
        Action::Delete,
        Action::Write,
        Action::Read,
        Action::Install,
        Action::GitMutation,
    ] {
        r.action = action;
        assert_eq!(p.decide(&r), Decision::Deny);
    }
    Ok(())
}
#[test]
fn deny_overrides_allow_and_ask() -> Result<(), ai_domain::ContractError> {
    let r = request()?;
    for rules in [
        vec![
            rule(&r, Decision::Allow),
            rule(&r, Decision::Ask),
            rule(&r, Decision::Deny),
        ],
        vec![rule(&r, Decision::Deny), rule(&r, Decision::Allow)],
    ] {
        let p = Policy::new(rules);
        assert_eq!(p.decide(&r), Decision::Deny);
        assert!(matches!(p.approve(&r, 1, 2), Err(Rejection::Denied)));
    }
    assert_eq!(
        Policy::new(vec![rule(&r, Decision::Allow), rule(&r, Decision::Ask)]).decide(&r),
        Decision::Ask
    );
    Ok(())
}
#[test]
fn approval_required_and_exact_arguments() -> Result<(), ai_domain::ContractError> {
    let r = request()?;
    let mut other = r.clone();
    other.fingerprint = [2; 32];
    let mut broad = rule(&r, Decision::Ask);
    broad.fingerprint = None;
    let p = Policy::new(vec![broad]);
    assert!(matches!(
        p.authorize(&r, None, 10),
        Err(Rejection::ApprovalRequired)
    ));
    assert!(matches!(
        p.authorize(&other, p.approve(&r, 10, 20).ok(), 11),
        Err(Rejection::Mismatch)
    ));
    assert!(p.authorize(&r, p.approve(&r, 10, 20).ok(), 11).is_ok());
    Ok(())
}
#[test]
fn approval_expiration_and_clock_rollback() -> Result<(), ai_domain::ContractError> {
    let r = request()?;
    let p = Policy::new(vec![rule(&r, Decision::Ask)]);
    assert!(matches!(
        p.approve(&r, 10, 10),
        Err(Rejection::InvalidLifetime)
    ));
    for now in [9, 20, 21] {
        assert!(matches!(
            p.authorize(&r, p.approve(&r, 10, 20).ok(), now),
            Err(Rejection::Expired)
        ));
    }
    if let Ok(auth) = p.authorize(&r, p.approve(&r, 10, 20).ok(), 11) {
        assert!(!auth.matches(&r, 20));
    } else {
        panic!("expected authorization");
    }
    Ok(())
}
#[test]
fn scope_isolation() -> Result<(), ai_domain::ContractError> {
    let r = request()?;
    let p = Policy::new(vec![rule(&r, Decision::Allow)]);
    let mut other = r.clone();
    other.scope.owner = OwnerId::parse("another")?;
    assert_eq!(p.decide(&other), Decision::Deny);
    other = r.clone();
    other.scope.conversation = None;
    assert_eq!(p.decide(&other), Decision::Deny);
    other = r.clone();
    other.scope.workspace = WorkspaceId::parse("another")?;
    assert_eq!(p.decide(&other), Decision::Deny);
    Ok(())
}
#[test]
fn approval_cannot_override_new_deny() -> Result<(), ai_domain::ContractError> {
    let r = request()?;
    let p = Policy::new(vec![rule(&r, Decision::Ask)]);
    let deny = Policy::new(vec![rule(&r, Decision::Deny)]);
    assert!(matches!(
        deny.authorize(&r, p.approve(&r, 10, 20).ok(), 11),
        Err(Rejection::Denied)
    ));
    Ok(())
}
