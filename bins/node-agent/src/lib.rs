//! F18/F19 isolated local inventory, supervisor and control contracts; not a remote agent.
pub mod control;
pub mod inventory;
pub mod resources;
pub mod supervisor;

#[cfg(feature = "cas-replication-lab")]
pub mod cas_replication;
