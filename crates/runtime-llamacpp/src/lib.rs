//! Candidate adapter for the documented llama-server interface. Laboratory only.
pub mod distributed;
pub mod gguf;
#[cfg(feature = "rpc-journal")]
pub mod rpc_journal;
pub mod rpc_supervisor;
pub mod sse;

/// Authenticated F20 layer receipt to F24 collector bridge.
#[cfg(feature = "f24-experiments")]
pub mod f24_receipts;
