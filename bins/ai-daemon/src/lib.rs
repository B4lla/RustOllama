//! Embeddable daemon services. No automatic provider activation.
#[cfg(all(target_os = "linux", feature = "claude-session-lab"))]
pub mod claude_service;
