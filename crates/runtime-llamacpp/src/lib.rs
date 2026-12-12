//! Candidate adapter for the documented llama-server interface. Laboratory only.
pub mod distributed;
pub mod gguf;
pub mod placement_search;
pub mod rpc_admission;
#[cfg(all(unix, feature = "rpc-journal"))]
pub mod rpc_store;
#[cfg(all(unix, feature = "rpc-journal"))]
pub mod rpc_recovery;
#[cfg(all(unix, feature = "rpc-node-control"))]
pub mod rpc_node_control;
#[cfg(feature = "rpc-journal")]
pub mod rpc_journal;
pub mod rpc_supervisor;
pub mod sse;
pub mod inference_probe;

/// Authenticated F20 layer receipt to F24 collector bridge.
#[cfg(feature = "f24-experiments")]
pub mod f24_receipts;
