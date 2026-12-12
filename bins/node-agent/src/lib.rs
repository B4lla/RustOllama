//! F18/F19 isolated local inventory, supervisor and control contracts; not a remote agent.
pub mod control;
pub mod inventory;
pub mod supervisor;

pub mod resources;

#[cfg(feature = "rpc-transport-host")]
pub mod transport;
#[cfg(all(target_os = "linux", feature = "rpc-transport-host"))]
pub mod transport_monitor;
#[cfg(feature = "remote-workspace-lab")]
pub mod remote_runner;
