//! Embeddable daemon services. No automatic provider activation.
#[cfg(all(target_os = "linux", feature = "claude-session-lab"))]
pub mod claude_service;

#[cfg(all(windows, feature = "claude-native-windows-lab"))]
pub mod claude_windows_service;

#[cfg(all(windows, feature = "claude-windows-profile-lab"))]
pub mod claude_windows_desktop;
