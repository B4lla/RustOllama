//! Host adapters used by the local daemon and its integration tests.
#[cfg(target_os = "linux")]
pub mod agent_catalog;
#[cfg(target_os = "linux")]
pub mod delegation_worker;
#[cfg(target_os = "linux")]
pub mod inference_worker;

#[cfg(all(target_os = "linux", feature = "claude-profile-lab"))]
pub mod claude_accounts;
#[cfg(all(target_os = "linux", feature = "claude-profile-lab"))]
pub mod claude_profile_provision;
#[cfg(all(target_os = "linux", feature = "claude-session-lab"))]
pub mod claude_observations;
#[cfg(all(target_os = "linux", feature = "claude-session-lab"))]
pub mod claude_runtime;
#[cfg(all(target_os = "linux", feature = "claude-session-lab"))]
pub mod claude_service;

#[cfg(all(target_os = "linux", feature = "credential-marketplace"))]
pub mod credential_marketplace;

#[cfg(all(target_os = "linux", feature = "credential-marketplace"))]
pub mod connector_installation;

#[cfg(all(target_os = "linux", feature = "remote-agent-host"))]
pub mod remote_agent_host;

#[cfg(all(target_os = "linux", feature = "rpc-transport-host"))]
pub mod inference_stop;
#[cfg(all(target_os = "linux", feature = "rpc-transport-host"))]
pub mod inference_transport;

#[cfg(all(target_os = "linux", feature = "browser-session-lab"))]
pub mod browser_host;

#[cfg(all(target_os = "linux", feature = "browser-inference-lab"))]
pub mod browser_inference;
#[cfg(all(any(target_os = "linux", windows), feature = "browser-session-lab"))]
mod browser_operations;
#[cfg(all(windows, feature = "browser-session-lab"))]
pub mod browser_owned;
#[cfg(all(target_os = "linux", feature = "browser-session-lab"))]
pub mod browser_rpc;

#[cfg(all(target_os = "linux", feature = "codex-provider-service"))]
pub mod codex_provider;
#[cfg(all(target_os = "linux", feature = "codex-provider-service"))]
pub mod codex_selection;
#[cfg(all(target_os = "linux", feature = "codex-provider-service"))]
pub mod codex_admission;

#[cfg(all(target_os = "linux", feature = "canonical-provider-host"))]
pub mod canonical_provider;

#[cfg(all(target_os = "linux", feature = "canonical-provider-host"))]
pub mod canonical_auth;

#[cfg(all(target_os = "linux", feature = "canonical-provider-host"))]
pub mod canonical_onboarding;

#[cfg(all(target_os = "linux", feature = "canonical-provider-host"))]
pub mod provider_auth_intents;

#[cfg(all(target_os = "linux", feature = "canonical-provider-host"))]
pub mod provider_auth_launcher;

#[cfg(all(target_os = "linux", feature = "canonical-provider-host"))]
pub mod native_registration;

#[cfg(all(target_os = "linux", feature = "linux-product-credentials"))]
pub mod product_credentials;

#[cfg(all(target_os = "linux", feature = "linux-product-credentials"))]
pub mod connector_dispatch_backend;

#[cfg(all(windows, feature = "claude-windows-profile-lab"))]
pub mod claude_windows_desktop;

#[cfg(all(windows, feature = "windows-product-credentials"))]
pub mod windows_product_credentials;

#[cfg(all(windows, feature = "windows-product-credentials"))]
mod windows_workspace;
