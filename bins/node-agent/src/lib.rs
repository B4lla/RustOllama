//! F18/F19 isolated local inventory, supervisor and control contracts; not a remote agent.
pub mod control;
pub mod workspace_channel;
pub mod inventory;
pub mod supervisor;
#[cfg(feature = "credential-result-client")]
pub use ai_ipc::credential_result;
#[cfg(feature = "credential-result-client")]
pub mod credential_receipts;
#[cfg(all(target_os = "linux", feature = "credential-pairing"))]
pub mod credential_pairing;
