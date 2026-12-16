//! F11 offline policy laboratory. No DNS, sockets, HTTP client, WebView or authentication.
//! All inputs (including resolved addresses and redirect counts) must come from a trusted host.
pub mod browser;
pub mod fetch;
use crate::{Action, Request, Scope};
use sha2::{Digest, Sha256};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};

const MAX_URL: usize = 4096;
const MAX_DOMAINS: usize = 128;
const MAX_ANSWERS: usize = 32;
const MAX_BODY: u64 = 16 * 1024 * 1024;
const MAX_REDIRECTS: u8 = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Disabled,
    Scope,
    InvalidUrl,
    InvalidPolicy,
    DomainDenied,
    Resolution,
    AddressDenied,
    PeerMismatch,
    RedirectLimit,
    BodyLimit,
}

/// Explicit caller-provided budgets, subject to conservative laboratory ceilings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub redirects: u8,
    pub wire_bytes: u64,
    pub decoded_bytes: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Target<'a> {
    url: &'a str,
    domain: &'a str,
}
impl<'a> Target<'a> {
    pub fn url(&self) -> &'a str {
        self.url
    }
    pub fn domain(&self) -> &'a str {
        self.domain
    }
}

fn valid_domain(domain: &str) -> bool {
    if domain.len() > 253 || !domain.contains('.') {
        return false;
    }
    // Canonical lower-case ASCII DNS names only. No literal IPs, local names,
    // trailing dot, IDN/punycode or ambiguous numeric final label in this lab.
    let Some(tld) = domain.rsplit('.').next() else {
        return false;
    };
    if tld.len() < 2 || !tld.bytes().all(|b| b.is_ascii_lowercase()) {
        return false;
    }
    if matches!(
        tld,
        "localhost" | "local" | "internal" | "invalid" | "test" | "onion" | "arpa" | "lan" | "home"
    ) {
        return false;
    }
    domain.split('.').all(|label| {
        !label.is_empty()
            && label.len() <= 63
            && !label.starts_with('-')
            && !label.ends_with('-')
            && !label.starts_with("xn--")
            && label
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    })
}

fn parse(url: &str) -> Result<Target<'_>, Error> {
    if url.len() > MAX_URL || !url.bytes().all(|b| (0x21..=0x7e).contains(&b)) {
        return Err(Error::InvalidUrl);
    }
    let rest = url.strip_prefix("https://").ok_or(Error::InvalidUrl)?;
    // Require explicit path, implicit HTTPS port, no credentials or fragments.
    let (domain, path) = rest.split_once('/').ok_or(Error::InvalidUrl)?;
    if !valid_domain(domain) {
        return Err(Error::InvalidUrl);
    }
    let bytes = path.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'%' {
            // Reject malformed escapes. The eventual HTTP adapter must compare
            // its parsed authority and exact request target; this is not a URL library.
            if i + 2 >= bytes.len()
                || !bytes[i + 1].is_ascii_hexdigit()
                || !bytes[i + 2].is_ascii_hexdigit()
            {
                return Err(Error::InvalidUrl);
            }
            let high = (bytes[i + 1] as char)
                .to_digit(16)
                .ok_or(Error::InvalidUrl)?;
            let low = (bytes[i + 2] as char)
                .to_digit(16)
                .ok_or(Error::InvalidUrl)?;
            let decoded = high * 16 + low;
            if decoded < 32 || decoded == 127 || decoded == u32::from(b'\\') {
                return Err(Error::InvalidUrl);
            }
            i += 3;
        } else if b.is_ascii_alphanumeric() || b"-._~!$&'()*+,;=:@/?".contains(&b) {
            i += 1;
        } else {
            return Err(Error::InvalidUrl);
        }
    }
    Ok(Target { url, domain })
}

/// Deliberately conservative IPv4 subset. IPv6 (including mapped IPv4) is denied
/// until address policy is audited. Not a complete special-purpose registry.
fn allowed_address(ip: IpAddr) -> bool {
    let IpAddr::V4(ip) = ip else {
        return false;
    };
    let [a, b, c, d] = ip.octets();
    !(matches!(a, 0 | 10 | 127 | 224..=255)
        || (a == 100 && (64..=127).contains(&b))
        || (a == 169 && b == 254)
        || (a == 172 && (16..=31).contains(&b))
        || (a == 192 && (b == 168 || (b == 0 && matches!(c, 0 | 2)) || (b == 88 && c == 99)))
        || (a == 198 && (matches!(b, 18 | 19) || (b == 51 && c == 100)))
        || (a == 203 && b == 0 && c == 113)
        || [a, b, c, d] == [168, 63, 129, 16]) // Azure platform virtual address
}

pub struct RemotePolicy {
    scope: Scope,
    domains: Vec<String>,
    limits: Limits,
    enabled: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub struct HopPlan<'a> {
    target: Target<'a>,
    peer: SocketAddr,
    request: Request,
}
impl<'a> HopPlan<'a> {
    pub fn target(&self) -> &Target<'a> {
        &self.target
    }
    pub fn peer(&self) -> SocketAddr {
        self.peer
    }
    pub fn request(&self) -> &Request {
        &self.request
    }
    /// A post-connect consistency check, NOT permission to connect first.
    pub fn check_peer(&self, actual: SocketAddr) -> Result<(), Error> {
        if self.peer == actual {
            Ok(())
        } else {
            Err(Error::PeerMismatch)
        }
    }
}

impl RemotePolicy {
    pub fn new(scope: Scope, domains: Vec<String>, limits: Limits) -> Result<Self, Error> {
        if scope.conversation.is_none()
            || domains.len() > MAX_DOMAINS
            || domains.iter().any(|d| !valid_domain(d))
            || limits.redirects > MAX_REDIRECTS
            || limits.wire_bytes == 0
            || limits.wire_bytes > MAX_BODY
            || limits.decoded_bytes == 0
            || limits.decoded_bytes > MAX_BODY
        {
            return Err(Error::InvalidPolicy);
        }
        Ok(Self {
            scope,
            domains,
            limits,
            enabled: false,
        })
    }
    /// Trusted host only. Does not grant broker permission or authenticate the caller.
    pub fn narrow(
        &mut self,
        scope: &Scope,
        enabled: bool,
        domains: Vec<String>,
        limits: Limits,
        host_authorized: bool,
    ) -> Result<(), Error> {
        if !host_authorized || scope != &self.scope {
            return Err(Error::Scope);
        }
        if domains.len() > MAX_DOMAINS
            || domains
                .iter()
                .any(|d| !valid_domain(d) || !self.domains.contains(d))
            || limits.redirects > self.limits.redirects
            || limits.wire_bytes == 0
            || limits.wire_bytes > self.limits.wire_bytes
            || limits.decoded_bytes == 0
            || limits.decoded_bytes > self.limits.decoded_bytes
        {
            return Err(Error::InvalidPolicy);
        }
        let unique: std::collections::BTreeSet<_> = domains.iter().collect();
        if unique.len() != domains.len() {
            return Err(Error::InvalidPolicy);
        }
        if enabled && !self.enabled {
            return Err(Error::Disabled);
        }
        self.domains = domains;
        self.limits = limits;
        self.enabled = enabled;
        Ok(())
    }
    pub fn settings(
        &self,
        scope: &Scope,
        host_authorized: bool,
    ) -> Result<(bool, &[String], Limits), Error> {
        if !host_authorized || scope != &self.scope {
            return Err(Error::Scope);
        }
        Ok((self.enabled, &self.domains, self.limits))
    }
    /// Trusted host only. Does not grant broker permission or authenticate the caller.
    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }
    /// Check BEFORE DNS (including for every redirect). No DNS is performed here.
    pub fn check_target<'a>(
        &self,
        scope: &Scope,
        url: &'a str,
        redirects_followed: u8,
    ) -> Result<Target<'a>, Error> {
        if !self.enabled {
            return Err(Error::Disabled);
        }
        if scope != &self.scope {
            return Err(Error::Scope);
        }
        if redirects_followed > self.limits.redirects {
            return Err(Error::RedirectLimit);
        }
        let target = parse(url)?;
        if !self.domains.iter().any(|d| d == target.domain) {
            return Err(Error::DomainDenied);
        }
        Ok(target)
    }
    /// Separate broker request BEFORE resolving. DNS itself is a network effect.
    /// A host must authorize this request before even consulting a resolver.
    pub fn dns_request(
        &self,
        scope: &Scope,
        url: &str,
        redirects_followed: u8,
    ) -> Result<Request, Error> {
        let target = self.check_target(scope, url, redirects_followed)?;
        let mut hash = Sha256::new();
        hash.update(b"f11-dns-v1\0");
        hash.update((target.url.len() as u64).to_be_bytes());
        hash.update(target.url.as_bytes());
        hash.update([redirects_followed, self.limits.redirects]);
        hash.update(self.limits.wire_bytes.to_be_bytes());
        hash.update(self.limits.decoded_bytes.to_be_bytes());
        Ok(Request {
            scope: scope.clone(),
            action: Action::Network,
            fingerprint: hash.finalize().into(),
        })
    }
    /// Check again after resolution; reject the whole set if ANY answer is unsafe.
    /// The future transport must pin the selected peer, preserve original TLS hostname,
    /// disable proxy/automatic redirects/re-resolution, and reauthorize at dispatch.
    pub fn plan_hop<'a>(
        &self,
        scope: &Scope,
        url: &'a str,
        redirects_followed: u8,
        answers: &[IpAddr],
        selected: Ipv4Addr,
    ) -> Result<HopPlan<'a>, Error> {
        let target = self.check_target(scope, url, redirects_followed)?;
        if answers.is_empty() || answers.len() > MAX_ANSWERS {
            return Err(Error::Resolution);
        }
        if !answers.iter().copied().all(allowed_address) {
            return Err(Error::AddressDenied);
        }
        if !answers.contains(&IpAddr::V4(selected)) {
            return Err(Error::Resolution);
        }
        let peer = SocketAddr::new(IpAddr::V4(selected), 443);
        let mut hash = Sha256::new();
        hash.update(b"f11-remote-get-v1\0");
        hash.update((url.len() as u64).to_be_bytes());
        hash.update(url.as_bytes());
        hash.update(selected.octets());
        hash.update(443u16.to_be_bytes());
        hash.update([redirects_followed, self.limits.redirects]);
        hash.update(self.limits.wire_bytes.to_be_bytes());
        hash.update(self.limits.decoded_bytes.to_be_bytes());
        let request = Request {
            scope: scope.clone(),
            action: Action::Network,
            fingerprint: hash.finalize().into(),
        };
        Ok(HopPlan {
            target,
            peer,
            request,
        })
    }
    /// Keep a single counter for the entire fetch, including redirect bodies.
    pub fn body_budget(&self) -> BodyBudget {
        BodyBudget {
            limits: self.limits,
            wire: 0,
            decoded: 0,
            failed: false,
        }
    }
}

pub struct BodyBudget {
    limits: Limits,
    wire: u64,
    decoded: u64,
    failed: bool,
}
impl BodyBudget {
    /// Charge incrementally before accepting/storing bytes. Failure is sticky.
    /// The caller must enforce limits during decoding, not after buffering.
    pub fn charge(&mut self, wire: u64, decoded: u64) -> Result<(), Error> {
        if self.failed {
            return Err(Error::BodyLimit);
        }
        match (
            self.wire.checked_add(wire),
            self.decoded.checked_add(decoded),
        ) {
            (Some(w), Some(d)) if w <= self.limits.wire_bytes && d <= self.limits.decoded_bytes => {
                self.wire = w;
                self.decoded = d;
                Ok(())
            }
            _ => {
                self.failed = true;
                Err(Error::BodyLimit)
            }
        }
    }
    pub fn usage(&self) -> (u64, u64) {
        (self.wire, self.decoded)
    }
}
