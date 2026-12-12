//! F18/F19 isolated local inventory, supervisor and control contracts; not a remote agent.
pub mod control;
pub mod inventory;
pub mod supervisor;

pub mod resources;

#[cfg(feature = "rpc-transport-host")]
pub mod transport;

#[cfg(all(feature = "rpc-transport-host", target_os = "linux"))]
pub mod transport_monitor;
#[cfg(feature = "credential-result-client")]
pub use ai_ipc::credential_result;
#[cfg(feature = "credential-result-client")]
pub mod credential_receipts;

#[cfg(feature = "rpc-tls-custody")]
pub mod transport_credentials;
#[cfg(all(target_os = "linux", feature = "credential-pairing"))]
pub mod credential_pairing;

#[cfg(all(feature = "rpc-transport-host", feature = "credential-result-client"))]
pub mod inference_stop;
