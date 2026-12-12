//! Candidate adapter for the documented llama-server interface. Laboratory only.
pub mod arc_probe;
pub mod distributed;
pub mod gguf;
pub mod phase_timings;
#[cfg(feature = "rpc-journal")]
pub mod placement_profile;
pub mod placement_search;
pub mod rpc_admission;
#[cfg(feature = "rpc-journal")]
pub mod rpc_journal;
#[cfg(feature = "rpc-layer-trace")]
pub mod rpc_layer_trace;
#[cfg(all(unix, feature = "rpc-node-control"))]
pub mod rpc_node_control;
#[cfg(feature = "rpc-transport")]
pub mod rpc_payload_proxy;
#[cfg(all(unix, feature = "rpc-journal"))]
pub mod rpc_recovery;
#[cfg(all(unix, feature = "rpc-journal"))]
pub mod rpc_store;
pub mod rpc_supervisor;
pub mod sse;

/// Authenticated F20 layer receipt to F24 collector bridge.
#[cfg(feature = "f24-experiments")]
pub mod f24_receipts;

#[cfg(feature = "rpc-transport")]
pub mod rpc_inventory;
#[cfg(feature = "rpc-mtls")]
pub mod rpc_mtls;
#[cfg(feature = "rpc-transport")]
pub mod rpc_relay;
#[cfg(all(feature = "rpc-mtls", feature = "rpc-journal"))]
pub mod rpc_route_ledger;
#[cfg(feature = "rpc-transport")]
pub mod rpc_route_policy;
#[cfg(feature = "rpc-mtls")]
pub mod rpc_sessions;
#[cfg(feature = "rpc-transport")]
pub mod rpc_ssh_profile;
