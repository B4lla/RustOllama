//! F17 evidence-based fit check. No hardware probe, placement or runtime load.
//! A passing result means only that supplied constraints fit an exact benchmark.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Profile {
    pub manifest_sha256: [u8; 32],
    /// Digest of backend/version/device/context-independent execution settings.
    pub runtime_sha256: [u8; 32],
    pub context_tokens: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Measurement {
    pub profile: Profile,
    pub evidence_sha256: [u8; 32],
    /// Independent, non-overlapping memory pools; caller must resolve shared RAM.
    pub peak_host_bytes: u64,
    pub peak_device_bytes: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Capacity {
    pub runtime_sha256: [u8; 32],
    pub host_bytes: u64,
    pub device_bytes: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fit {
    Unknown,
    ContextExceedsManifest,
    HostMemoryInsufficient,
    DeviceMemoryInsufficient,
    MeasuredFit,
}
/// Inputs from the trusted host only. Manifest context limit and benchmark must
/// be established separately. No assumption that file size equals memory use.
pub fn assess(
    profile: Profile,
    manifest_context: Option<u64>,
    measurement: Option<Measurement>,
    capacity: Option<Capacity>,
) -> Fit {
    if profile.manifest_sha256 == [0; 32]
        || profile.runtime_sha256 == [0; 32]
        || profile.context_tokens == 0
    {
        return Fit::Unknown;
    }
    let Some(context) = manifest_context.filter(|n| *n > 0) else {
        return Fit::Unknown;
    };
    if profile.context_tokens > context {
        return Fit::ContextExceedsManifest;
    }
    let (Some(m), Some(c)) = (measurement, capacity) else {
        return Fit::Unknown;
    };
    if m.profile != profile
        || m.evidence_sha256 == [0; 32]
        || c.runtime_sha256 != profile.runtime_sha256
        || (m.peak_host_bytes == 0 && m.peak_device_bytes == 0)
    {
        return Fit::Unknown;
    }
    if m.peak_host_bytes > c.host_bytes {
        return Fit::HostMemoryInsufficient;
    }
    if m.peak_device_bytes > c.device_bytes {
        return Fit::DeviceMemoryInsufficient;
    }
    Fit::MeasuredFit
}
