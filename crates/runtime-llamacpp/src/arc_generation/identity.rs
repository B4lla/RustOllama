//! Corroboration of a reviewed PCI binding with two live tool inventories.
//! Inventory matches are not firmware/vendor attestation.
use super::{UPSTREAM_COMMIT, failure};
use ai_runtime::native_probe::{Helper, read_reviewed_capture, reviewed_file};
use ai_runtime_llamacpp::arc_probe::{self, Backend, Capture, Device};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::io;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_PCI_REVIEW: usize = 4096;
const MAX_INVENTORY: usize = 32 * 1024;
const MAX_REVIEW_AGE: u64 = 600;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PciReview {
    schema: u32,
    observed_at: u64,
    bdf: String,
    hardware_id: String,
    driver_version: String,
}

pub fn canonical_pci_id(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 12 || b[4] != b':' || b[7] != b':' || b[10] != b'.' {
        return false;
    }
    let lower_hex = |i| matches!(b[i], b'0'..=b'9' | b'a'..=b'f');
    (0..4).chain(5..7).chain(8..10).all(lower_hex)
        && matches!(b[8], b'0' | b'1')
        && matches!(b[11], b'0'..=b'7')
}

fn intel_pci_id(s: &str) -> bool {
    let Some(rest) = s.strip_prefix("PCI\\VEN_8086&DEV_") else {
        return false;
    };
    let dev = rest.split('&').next().unwrap_or("");
    s.len() <= 256
        && dev.len() == 4
        && dev
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'A'..=b'F'))
        && s.bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b"_&\\".contains(&b))
}

fn driver_version(s: &str) -> bool {
    let parts: Vec<_> = s.split('.').collect();
    (2..=4).contains(&parts.len())
        && parts.iter().all(|p| {
            (1..=5).contains(&p.len())
                && p.bytes().all(|b| b.is_ascii_digit())
                && p.parse::<u16>().is_ok()
        })
}

fn validate_pci_pinned(data: &[u8], bdf: &str, now: u64) -> io::Result<PciReview> {
    let review: PciReview =
        serde_json::from_slice(data).map_err(|_| failure("invalid Intel PCI review"))?;
    if review.schema != 1
        || !canonical_pci_id(&review.bdf)
        || review.bdf != bdf
        || !intel_pci_id(&review.hardware_id)
        || !driver_version(&review.driver_version)
    {
        return Err(failure(
            "PCI review does not match the reviewed Intel adapter",
        ));
    }
    if review.observed_at == 0
        || now
            .checked_sub(review.observed_at)
            .is_none_or(|age| age > MAX_REVIEW_AGE)
    {
        return Err(failure("Intel PCI review is stale or in the future"));
    }
    Ok(review)
}

pub struct Binding {
    device: Device,
    pci: PciReview,
    arc: Helper,
    server: Helper,
}

impl Binding {
    pub fn reviewed(
        device: Device,
        pci_path: &Path,
        pci_hash: &str,
        arc: Helper,
        server: Helper,
    ) -> io::Result<Self> {
        let bdf = device
            .runtime_id
            .as_deref()
            .ok_or_else(|| failure("reviewed PCI address required"))?;
        let (path, checked) = reviewed_file(
            pci_path.as_os_str(),
            OsStr::new(pci_hash),
            1..=MAX_PCI_REVIEW as u64,
        )?;
        let data = read_reviewed_capture(path.as_os_str(), MAX_PCI_REVIEW)?;
        use sha2::{Digest, Sha256};
        if <[u8; 32]>::from(Sha256::digest(&data)) != checked {
            return Err(failure("Intel PCI review changed during read"));
        }
        let pci = validate_pci_pinned(&data, bdf, current_time()?)?;
        Ok(Self {
            device,
            pci,
            arc,
            server,
        })
    }

    pub async fn check_live(&self) -> io::Result<()> {
        self.check_age()?;
        let data = self
            .arc
            .capture(&["inventory"], arc_probe::MAX_CAPTURE)
            .await?;
        check_arc_inventory(&data, &self.device)?;
        let data = self
            .server
            .capture(&["--list-devices"], MAX_INVENTORY)
            .await?;
        let description = self
            .device
            .description
            .as_deref()
            .ok_or_else(|| failure("reviewed Vulkan description required"))?;
        check_server_inventory(&data, &self.device.name, description)?;
        self.check_age()
    }

    fn check_age(&self) -> io::Result<()> {
        if current_time()?
            .checked_sub(self.pci.observed_at)
            .is_none_or(|age| age > MAX_REVIEW_AGE)
        {
            return Err(failure("Intel PCI review is stale or in the future"));
        }
        Ok(())
    }
}

fn current_time() -> io::Result<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .map_err(|_| failure("cannot determine PCI review age"))
}

fn check_arc_inventory(data: &[u8], reviewed: &Device) -> io::Result<()> {
    let capture = arc_probe::parse(data).map_err(|_| failure("invalid live Arc inventory"))?;
    let Capture::Inventory(inventory) = capture else {
        return Err(failure("live Arc inventory required"));
    };
    let selected = inventory
        .devices()
        .iter()
        .find(|d| d.backend == Backend::Vulkan && d.name == reviewed.name);
    if inventory.revision().as_str() != UPSTREAM_COMMIT
        || inventory.variant() != Backend::Vulkan
        || selected.is_none_or(|d| {
            d.kind != reviewed.kind
                || d.runtime_id != reviewed.runtime_id
                || d.description != reviewed.description
        })
        || inventory
            .devices()
            .iter()
            .filter(|d| d.backend == Backend::Vulkan && d.runtime_id == reviewed.runtime_id)
            .count()
            != 1
    {
        return Err(failure(
            "live Arc inventory no longer matches the reviewed PCI adapter",
        ));
    }
    Ok(())
}

fn check_server_inventory(data: &[u8], name: &str, expected: &str) -> io::Result<()> {
    let invalid = || failure("unexpected or ambiguous llama-server device inventory");
    let text = std::str::from_utf8(data).map_err(|_| invalid())?;
    if !text.ends_with('\n') {
        return Err(invalid());
    }
    let mut lines = text.lines();
    if lines.next() != Some("Available devices:") {
        return Err(invalid());
    }
    let mut devices = BTreeMap::new();
    for row in lines {
        if row == "  (none)" {
            return Err(failure(
                "llama-server did not enumerate the reviewed Vulkan adapter",
            ));
        }
        let (device, rest) = row
            .strip_prefix("  ")
            .and_then(|r| r.split_once(": "))
            .ok_or_else(invalid)?;
        let rest = rest.strip_suffix(" MiB free)").ok_or_else(invalid)?;
        let (description, total_and_free) = rest.rsplit_once(" (").ok_or_else(invalid)?;
        let (total, free) = total_and_free.split_once(" MiB, ").ok_or_else(invalid)?;
        if !arc_probe::token(device)
            || description.is_empty()
            || description.len() > 512
            || description.chars().any(char::is_control)
            || devices.len() >= 32
            || total.parse::<u64>().is_err()
            || free.parse::<u64>().is_err()
            || devices.insert(device, description).is_some()
        {
            return Err(invalid());
        }
    }
    if devices.get(name) != Some(&expected) {
        return Err(failure("llama-server Vulkan alias or description changed"));
    }
    // llama-server exposes a name/description, not its PCI address. Two Vulkan
    // adapters with the same description cannot be safely distinguished here.
    if devices
        .iter()
        .filter(|(alias, label)| alias.starts_with("Vulkan") && **label == expected)
        .count()
        != 1
    {
        return Err(invalid());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pci_review_is_exact_intel_current_and_canonical() {
        let fresh = br#"{"schema":1,"observed_at":100,"bdf":"0000:00:02.0","hardware_id":"PCI\\VEN_8086&DEV_7D55","driver_version":"32.0.101.6557"}"#;
        assert!(validate_pci_pinned(fresh, "0000:00:02.0", 700).is_ok());
        assert!(validate_pci_pinned(fresh, "0000:00:02.0", 701).is_err());
        assert!(validate_pci_pinned(fresh, "0000:00:02.0", 99).is_err());
        assert!(validate_pci_pinned(fresh, "0000:00:03.0", 100).is_err());
        assert!(!canonical_pci_id("0000:00:22.0"));
        assert!(!intel_pci_id("PCI\\VEN_10DE&DEV_7D55"));
    }
    #[test]
    fn server_lists_unique_description_even_with_parentheses() {
        let a = "Available devices:\r\n  Vulkan0: Intel(R) Arc(TM) Graphics (1024 MiB, 768 MiB free)\r\n";
        let d = "Intel(R) Arc(TM) Graphics";
        assert!(check_server_inventory(a.as_bytes(), "Vulkan0", d).is_ok());
        let ambiguous = format!("{a}  Vulkan1: {d} (512 MiB, 0 MiB free)\n");
        assert!(check_server_inventory(ambiguous.as_bytes(), "Vulkan0", d).is_err());
        assert!(check_server_inventory(a.as_bytes(), "Vulkan1", d).is_err());
        assert!(check_server_inventory(a.as_bytes(), "Vulkan0", "Other adapter").is_err());
    }
}
