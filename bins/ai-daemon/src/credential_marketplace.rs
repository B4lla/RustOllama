//! Connect F17 account removal to the principal-wide credential authority.
//! The caller is the authenticated host, not a model or a remote worker.
//! Local tool exposure alone is not credential revocation.
use ai_provider_gateway::{
    AccountId, AccountKey, ProviderId,
    credential_broker::{Grant, host},
    credential_vault::OsStore,
};
use ai_tool_broker::connectors::{Binding, ConnectorManager, Error as CatalogError};

#[derive(Debug)]
pub enum Error {
    Denied,
    Store(ai_persistence::StoreError),
    Unsupported,
    Stale,
    Catalog(CatalogError),
    Authority(host::Error),
    /// Durable authority may already have changed. Refresh the projection;
    /// never restore an old account binding to compensate.
    Projection(CatalogError),
}

pub struct Revocation {
    pub revision: u64,
    pub stop_grants: Vec<Grant>,
}

fn reviewed_account(
    manager: &mut ConnectorManager,
    binding: &Binding,
    expected: u64,
    now: u64,
    confirmed: bool,
) -> Result<AccountKey, Error> {
    if !confirmed {
        return Err(Error::Denied);
    }
    // Only the providers owned by the F18 typed connector registry.
    // Other connectors must use their own verified authority.
    if !matches!(binding.key.connector.as_str(), "vercel" | "neon" | "stripe") {
        return Err(Error::Unsupported);
    }
    let snapshot = manager
        .selection_snapshot(now, true)
        .map_err(Error::Catalog)?;
    if snapshot.revision != expected
        || !snapshot.connectors.iter().any(|entry| {
            entry
                .accounts
                .iter()
                .any(|account| &account.binding == binding)
        })
    {
        return Err(Error::Stale);
    }
    Ok(AccountKey {
        owner: manager.scope().owner.clone(),
        provider: ProviderId::parse(&binding.key.connector).map_err(|_| Error::Denied)?,
        account: AccountId::parse(&binding.key.account).map_err(|_| Error::Denied)?,
    })
}

/// The host must authorize the exact *principal-wide account* revocation,
/// not just removal of one conversation's exposure. Hold the authenticated
/// manager and shared credential service guards through this call.
/// Revokes durable grants first and removes local exposure only afterwards.
/// F18 verifies owner, journal integrity, and signals running supervisors.
/// Does not erase the OS credential or claim remote token invalidation;
/// those require separate, explicitly reviewed cleanup.
pub async fn revoke_account<B: OsStore>(
    instance: &ai_persistence::Instance,
    uid: u32,
    manager: &mut ConnectorManager,
    authority: &mut host::Service<B>,
    binding: &Binding,
    expected: u64,
    now: u64,
    confirmed: bool,
) -> Result<Revocation, Error> {
    // The host derives uid from the OS and retains the F01 instance lease.
    // No model-supplied scope can initiate principal-wide revocation.
    instance
        .verify_live_tool_scope(uid, manager.scope())
        .await
        .map_err(Error::Store)?;
    let account = reviewed_account(manager, binding, expected, now, confirmed)?;
    let result = authority.revoke_account(now, &account).await;
    // Even on uncertain persistence, suppress stale local tool exposure.
    // Do not retry the authority or claim success until it is reconciled.
    let projection = manager.disable_account_exposure(&binding.key, expected, true);
    let stop_grants = result.map_err(Error::Authority)?;
    let revision = projection.map_err(Error::Projection)?;
    Ok(Revocation {
        revision,
        stop_grants,
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use ai_tool_broker::{
        Scope,
        connectors::{AccountKey as CatalogAccount, Environment, Manifest, Transport},
    };

    #[test]
    fn exact_binding_revision_and_confirmation_are_required() {
        let scope =
            Scope::parse_operator_scope("owner", "workspace", None, "conversation").unwrap();
        let mut manager = ConnectorManager::new(scope, [1; 32]).unwrap();
        manager
            .install_reviewed(Manifest {
                connector: "vercel".into(),
                version: "1".into(),
                manifest_sha256: [2; 32],
                transport: Transport::RemoteHttp,
            })
            .unwrap();
        let binding = Binding {
            key: CatalogAccount {
                connector: "vercel".into(),
                account: "account".into(),
            },
            manifest_sha256: [2; 32],
            target_sha256: [3; 32],
            environment: Environment::Development,
            policy_revision: 1,
        };
        manager
            .observe_connection(binding.clone(), vec![], 10, 100)
            .unwrap();
        let revision = manager.selection_snapshot(10, true).unwrap().revision;
        assert!(matches!(
            reviewed_account(&mut manager, &binding, revision, 10, false),
            Err(Error::Denied)
        ));
        assert!(matches!(
            reviewed_account(&mut manager, &binding, revision - 1, 10, true),
            Err(Error::Stale)
        ));
        let mut other = binding.clone();
        other.target_sha256 = [4; 32];
        assert!(matches!(
            reviewed_account(&mut manager, &other, revision, 10, true),
            Err(Error::Stale)
        ));
        let key = reviewed_account(&mut manager, &binding, revision, 10, true).unwrap();
        assert_eq!(key.owner.as_str(), "owner");
        assert_eq!(key.provider.as_str(), "vercel");
        assert_eq!(key.account.as_str(), "account");
    }
}
