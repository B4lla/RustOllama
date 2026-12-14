#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_domain::{ConversationId, OwnerId, WorkspaceId};
use ai_tool_broker::connectors::*;
use ai_tool_broker::toolset::{ToolDescriptor, ToolExposureMode, ToolKey};
use ai_tool_broker::{Action, Scope};
fn manager(chat: &str, epoch: u8) -> ConnectorManager {
    ConnectorManager::new(
        Scope {
            owner: OwnerId::parse("owner").unwrap(),
            workspace: WorkspaceId::parse("work").unwrap(),
            project: None,
            conversation: Some(ConversationId::parse(chat).unwrap()),
        },
        [epoch; 32],
    )
    .unwrap()
}
fn manifest(version: &str, hash: u8) -> Manifest {
    Manifest {
        connector: "stripe".into(),
        version: version.into(),
        manifest_sha256: [hash; 32],
        transport: Transport::RemoteHttp,
    }
}
fn binding(account: &str) -> Binding {
    Binding {
        key: AccountKey {
            connector: "stripe".into(),
            account: account.into(),
        },
        manifest_sha256: [1; 32],
        target_sha256: [2; 32],
        environment: Environment::Test,
        policy_revision: 1,
    }
}
fn tool(b: &Binding, action: Action) -> ToolDescriptor {
    ToolDescriptor {
        key: ToolKey {
            connector: b.key.connector.clone(),
            account: b.key.account.clone(),
            name: "fixture".into(),
            version: "v1".into(),
        },
        description: "Synthetic tool".into(),
        schema_sha256: [3; 32],
        action,
    }
}
fn setup(b: &Binding, action: Action) -> (ConnectorManager, ToolDescriptor) {
    let mut m = manager("chat", 1);
    let d = tool(b, action);
    m.install_reviewed(manifest("v1", 1)).unwrap();
    m.observe_connection(b.clone(), vec![d.clone()], 10, 100)
        .unwrap();
    (m, d)
}
#[test]
fn catalog_is_not_installation_or_connection() {
    let mut m = manager("chat", 1);
    let b = binding("a");
    assert_eq!(INITIAL_CATALOG.len(), 5);
    assert_eq!(m.health(&b.key, 1), Err(Error::Missing));
    m.install_reviewed(manifest("v1", 1)).unwrap();
    assert_eq!(m.health(&b.key, 2), Ok(Health::Installed));
    assert!(m.exposed(&b, false, 2).is_err());
}
#[test]
fn default_off_and_lazy_selection() {
    let b = binding("a");
    let (mut m, d) = setup(&b, Action::Read);
    assert_eq!(m.health(&b.key, 11), Ok(Health::Connected));
    assert!(m.exposed(&b, false, 11).unwrap().is_empty());
    assert_eq!(m.exposure(&b, &d.key, 11), Err(Error::Denied));
    m.select(&b, &d.key, ToolExposureMode::OnDemand, 12)
        .unwrap();
    assert!(m.exposed(&b, true, 12).unwrap().is_empty());
    assert_eq!(m.exposed(&b, false, 12).unwrap().len(), 1);
    assert_eq!(m.health(&b.key, 12), Ok(Health::Enabled));
}
#[test]
fn off_then_on_invalidates_old_exposure() {
    let b = binding("a");
    let (mut m, d) = setup(&b, Action::Read);
    m.select(&b, &d.key, ToolExposureMode::AlwaysExposed, 11)
        .unwrap();
    let e = m.exposure(&b, &d.key, 11).unwrap();
    assert_eq!(m.preflight(&e, &b, 12), Ok(Review::SeparatePolicy));
    m.select(&b, &d.key, ToolExposureMode::Off, 13).unwrap();
    m.select(&b, &d.key, ToolExposureMode::AlwaysExposed, 14)
        .unwrap();
    assert_eq!(m.preflight(&e, &b, 14), Err(Error::Stale));
}
#[test]
fn account_target_and_policy_are_exact() {
    let b = binding("a");
    let (mut m, d) = setup(&b, Action::Read);
    m.select(&b, &d.key, ToolExposureMode::OnDemand, 11)
        .unwrap();
    let e = m.exposure(&b, &d.key, 11).unwrap();
    for other in [
        binding("b"),
        Binding {
            target_sha256: [9; 32],
            ..b.clone()
        },
        Binding {
            policy_revision: 2,
            ..b.clone()
        },
        Binding {
            environment: Environment::Production,
            ..b.clone()
        },
    ] {
        assert_eq!(m.preflight(&e, &other, 12), Err(Error::Stale));
    }
}
#[test]
fn multiple_accounts_no_fallback() {
    let a = binding("a");
    let b = binding("b");
    let (mut m, d) = setup(&a, Action::Read);
    let other = tool(&b, Action::Read);
    m.observe_connection(b.clone(), vec![other.clone()], 11, 100)
        .unwrap();
    assert_eq!(
        m.select(&a, &other.key, ToolExposureMode::OnDemand, 12),
        Err(Error::Denied)
    );
    m.disconnect(&a.key).unwrap();
    assert!(
        m.select(&a, &d.key, ToolExposureMode::OnDemand, 13)
            .is_err()
    );
    assert_eq!(m.health(&b.key, 13), Ok(Health::Connected));
}
#[test]
fn failed_refresh_revokes_previous_observation() {
    let b = binding("a");
    let (mut m, d) = setup(&b, Action::Read);
    m.select(&b, &d.key, ToolExposureMode::OnDemand, 11)
        .unwrap();
    let e = m.exposure(&b, &d.key, 11).unwrap();
    assert_eq!(
        m.observe_connection(b.clone(), vec![d.clone(), d], 12, 100),
        Err(Error::Duplicate)
    );
    assert_eq!(m.health(&b.key, 12), Ok(Health::Installed));
    assert_eq!(m.preflight(&e, &b, 12), Err(Error::Stale));
}
#[test]
fn expiry_and_clock_regression_fail_closed() {
    let b = binding("a");
    let (mut m, d) = setup(&b, Action::Read);
    m.select(&b, &d.key, ToolExposureMode::OnDemand, 11)
        .unwrap();
    let e = m.exposure(&b, &d.key, 11).unwrap();
    assert_eq!(m.health(&b.key, 100), Ok(Health::Expired));
    assert_eq!(m.preflight(&e, &b, 100), Err(Error::Unavailable));
    assert_eq!(m.preflight(&e, &b, 99), Err(Error::Clock));
}
#[test]
fn write_and_production_require_specific_approval() {
    for (environment, action) in [
        (Environment::Test, Action::Write),
        (Environment::Production, Action::Read),
    ] {
        let b = Binding {
            environment,
            ..binding("a")
        };
        let (mut m, d) = setup(&b, action);
        m.select(&b, &d.key, ToolExposureMode::OnDemand, 11)
            .unwrap();
        let e = m.exposure(&b, &d.key, 11).unwrap();
        assert_eq!(m.preflight(&e, &b, 12), Ok(Review::SpecificApproval));
    }
}
#[test]
fn update_rollback_and_uninstall_drop_accounts() {
    let b = binding("a");
    let (mut m, d) = setup(&b, Action::Read);
    m.select(&b, &d.key, ToolExposureMode::OnDemand, 11)
        .unwrap();
    let e = m.exposure(&b, &d.key, 11).unwrap();
    m.install_reviewed(manifest("v2", 4)).unwrap();
    m.install_reviewed(manifest("v1", 1)).unwrap();
    assert_eq!(m.preflight(&e, &b, 12), Err(Error::Stale));
    assert_eq!(m.health(&b.key, 12), Ok(Health::Installed));
    m.uninstall("stripe").unwrap();
    assert_eq!(m.health(&b.key, 12), Err(Error::Missing));
}
#[test]
fn scope_and_epoch_prevent_replay() {
    let b = binding("a");
    let (mut m, d) = setup(&b, Action::Read);
    m.select(&b, &d.key, ToolExposureMode::OnDemand, 11)
        .unwrap();
    let e = m.exposure(&b, &d.key, 11).unwrap();
    for (chat, epoch) in [("other", 1), ("chat", 2)] {
        let mut other = manager(chat, epoch);
        other.install_reviewed(manifest("v1", 1)).unwrap();
        other
            .observe_connection(b.clone(), vec![d.clone()], 10, 100)
            .unwrap();
        other
            .select(&b, &d.key, ToolExposureMode::OnDemand, 11)
            .unwrap();
        assert_eq!(other.preflight(&e, &b, 12), Err(Error::Stale));
    }
}
#[test]
fn no_grants_block_and_revoke_clears_all() {
    let b = binding("a");
    let (mut m, d) = setup(&b, Action::Read);
    m.observe_connection(b.clone(), vec![], 12, 100).unwrap();
    assert_eq!(m.health(&b.key, 12), Ok(Health::Blocked));
    assert_eq!(
        m.select(&b, &d.key, ToolExposureMode::OnDemand, 12),
        Err(Error::Denied)
    );
    m.revoke_all().unwrap();
    assert_eq!(m.health(&b.key, 13), Ok(Health::Installed));
}
#[test]
fn schema_version_and_account_mismatch_rejected() {
    let b = binding("a");
    let (mut m, mut d) = setup(&b, Action::Read);
    d.key.version = "v2".into();
    assert_eq!(
        m.observe_connection(b.clone(), vec![d], 12, 100),
        Err(Error::Invalid)
    );
    let d = tool(&binding("b"), Action::Read);
    assert_eq!(
        m.observe_connection(b.clone(), vec![d], 13, 100),
        Err(Error::Invalid)
    );
}
