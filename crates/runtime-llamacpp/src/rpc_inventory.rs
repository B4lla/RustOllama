//! Bounded import of local OS network observations. These observations are
//! advisory, not authenticated peer identity, permissions or physical NIC proof.
use crate::rpc_route_policy::Candidate;
use serde::{Deserialize, Serialize};
use std::net::{IpAddr, SocketAddr};

pub const MAX_CAPTURE_BYTES: usize = 1024 * 1024;
const MAX_INTERFACES: usize = 256;
const MAX_ADDRESSES: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Capacity,
    Missing,
    Changed,
    Stale,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Interface {
    pub id: u64,
    pub name: String,
    pub mtu: u32,
    pub up: bool,
    pub addresses: Vec<IpAddr>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Inventory {
    pub interfaces: Vec<Interface>,
}

#[derive(Deserialize)]
struct LinuxInterface {
    ifindex: u64,
    ifname: String,
    mtu: u32,
    flags: Vec<String>,
    operstate: String,
    addr_info: Vec<LinuxAddress>,
}

#[derive(Deserialize)]
struct LinuxAddress {
    family: String,
    local: IpAddr,
    #[serde(default)]
    tentative: bool,
    #[serde(default)]
    dadfailed: bool,
    #[serde(default)]
    deprecated: bool,
}

fn decode<T: serde::de::DeserializeOwned>(raw: &[u8]) -> Result<T, Error> {
    if raw.len() > MAX_CAPTURE_BYTES {
        return Err(Error::Capacity);
    }
    serde_json::from_slice(raw).map_err(|_| Error::Invalid)
}

fn normalize(mut interfaces: Vec<Interface>) -> Result<Inventory, Error> {
    if interfaces.len() > MAX_INTERFACES {
        return Err(Error::Capacity);
    }
    interfaces.sort_by_key(|row| row.id);
    for row in &mut interfaces {
        if row.id == 0
            || row.name.is_empty()
            || row.name.len() > 256
            || row.name.chars().any(char::is_control)
            || row.mtu == 0
        {
            return Err(Error::Invalid);
        }
        if row.addresses.len() > MAX_ADDRESSES {
            return Err(Error::Capacity);
        }
        row.addresses.sort_unstable();
        row.addresses.dedup();
    }
    if interfaces.windows(2).any(|pair| pair[0].id == pair[1].id) {
        return Err(Error::Invalid);
    }
    Ok(Inventory { interfaces })
}

/// Import output of Linux ip -j address show. Link state is conservative:
/// UNKNOWN is not promoted to UP, and unusable addresses are omitted.
pub fn linux_addresses(raw: &[u8]) -> Result<Inventory, Error> {
    let rows: Vec<LinuxInterface> = decode(raw)?;
    let mut interfaces = Vec::new();
    if rows.len() > MAX_INTERFACES {
        return Err(Error::Capacity);
    }
    for row in rows {
        if row.addr_info.len() > MAX_ADDRESSES {
            return Err(Error::Capacity);
        }
        let mut addresses = Vec::new();
        for address in row.addr_info {
            if (address.family == "inet" && !address.local.is_ipv4())
                || (address.family == "inet6" && !address.local.is_ipv6())
                || !matches!(address.family.as_str(), "inet" | "inet6")
            {
                return Err(Error::Invalid);
            }
            if !address.tentative && !address.dadfailed && !address.deprecated {
                addresses.push(address.local);
            }
        }
        interfaces.push(Interface {
            id: row.ifindex,
            name: row.ifname,
            mtu: row.mtu,
            up: row.operstate == "UP"
                && row.flags.iter().any(|flag| flag == "UP")
                && row.flags.iter().any(|flag| flag == "LOWER_UP"),
            addresses,
        });
    }
    normalize(interfaces)
}

/// Import the explicit normalized Windows IP-interface capture. Its link
/// state is advisory; Windows port-specific route observation is not provided.
pub fn windows_addresses(raw: &[u8]) -> Result<Inventory, Error> {
    normalize(decode(raw)?)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Query {
    pub local: SocketAddr,
    pub peer: SocketAddr,
}

#[derive(Deserialize)]
struct LinuxRoute {
    dst: IpAddr,
    dev: String,
    from: Option<IpAddr>,
    prefsrc: Option<IpAddr>,
    gateway: Option<IpAddr>,
    #[serde(rename = "type")]
    kind: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Observation {
    query: Query,
    interface: Interface,
    gateway: Option<IpAddr>,
    observed_at: u64,
}

fn private(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => ip.is_private(),
        IpAddr::V6(ip) => ip.is_unique_local(),
    }
}

/// Import a single Linux route-get result for the exact TCP tuple supplied
/// by the trusted collector. The JSON itself does not attest the command
/// arguments, namespace, clock or that the collector ran it.
pub fn linux_route(
    inventory: &Inventory,
    raw: &[u8],
    query: Query,
    observed_at: u64,
) -> Result<Observation, Error> {
    if query.local.port() == 0
        || query.peer.port() == 0
        || !private(query.local.ip())
        || !private(query.peer.ip())
        || query.local.ip() == query.peer.ip()
        || query.local.is_ipv4() != query.peer.is_ipv4()
    {
        return Err(Error::Invalid);
    }
    let rows: Vec<LinuxRoute> = decode(raw)?;
    let [row] = rows.as_slice() else {
        return Err(Error::Invalid);
    };
    if row.dst != query.peer.ip()
        || row.from.or(row.prefsrc) != Some(query.local.ip())
        || row.from.is_some_and(|ip| ip != query.local.ip())
        || row.prefsrc.is_some_and(|ip| ip != query.local.ip())
        || row.kind.as_deref().is_some_and(|kind| kind != "unicast")
        || row
            .gateway
            .is_some_and(|ip| !private(ip) || ip.is_ipv4() != query.local.is_ipv4())
    {
        return Err(Error::Changed);
    }
    let mut matches = inventory
        .interfaces
        .iter()
        .filter(|nic| nic.name == row.dev);
    let nic = matches.next().ok_or(Error::Missing)?;
    if matches.next().is_some() || !nic.up || !nic.addresses.contains(&query.local.ip()) {
        return Err(Error::Changed);
    }
    Ok(Observation {
        query,
        interface: nic.clone(),
        gateway: row.gateway,
        observed_at,
    })
}

impl Observation {
    /// Compare a fresh live observation to the immutable reviewed baseline.
    /// Unlike admission, only the new observation's age is checked; the
    /// caller still enforces the original route/measurement/lease expiry.
    pub fn check_live(
        &self,
        latest: &Self,
        candidate: Candidate,
        query: Query,
        now: u64,
        max_age: u64,
    ) -> Result<(), Error> {
        if max_age == 0
            || self.observed_at > latest.observed_at
            || latest.observed_at > now
            || now - latest.observed_at > max_age
            || now >= candidate.expires_at
        {
            return Err(Error::Stale);
        }
        if self.query != query
            || latest.query != query
            || self.interface != latest.interface
            || self.gateway != latest.gateway
            || candidate.interface != latest.interface.id
            || candidate.source != query.local.ip()
            || candidate.destination != query.peer.ip()
            || !candidate.link_up
            || candidate.revoked
        {
            return Err(Error::Changed);
        }
        Ok(())
    }

    /// Require two matching observations surrounding host review. Changes in
    /// addresses, MTU, interface, gateway or tuple invalidate the admission.
    pub fn revalidate(
        &self,
        latest: &Self,
        candidate: Candidate,
        query: Query,
        now: u64,
        max_age: u64,
    ) -> Result<(), Error> {
        if max_age == 0
            || self.observed_at > latest.observed_at
            || latest.observed_at > now
            || now - self.observed_at > max_age
        {
            return Err(Error::Stale);
        }
        if self.query != query
            || latest.query != query
            || self.interface != latest.interface
            || self.gateway != latest.gateway
            || candidate.interface != latest.interface.id
            || candidate.source != query.local.ip()
            || candidate.destination != query.peer.ip()
            || !candidate.link_up
            || candidate.revoked
        {
            return Err(Error::Changed);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::rpc_route_policy::Profile;

    const ADDR: &[u8] = br#"[{"ifindex":2,"ifname":"eth0","mtu":1500,
        "flags":["UP","LOWER_UP"],"operstate":"UP","addr_info":[
        {"family":"inet","local":"192.168.10.1"},
        {"family":"inet6","local":"fd00::1","tentative":true}]}]"#;
    const ROUTE: &[u8] = br#"[{"dst":"192.168.10.2","from":"192.168.10.1",
        "dev":"eth0","type":"unicast"}]"#;

    fn query() -> Query {
        Query {
            local: "192.168.10.1:23456".parse().unwrap(),
            peer: "192.168.10.2:23457".parse().unwrap(),
        }
    }

    fn candidate() -> Candidate {
        let q = query();
        Candidate {
            id: 1,
            interface: 2,
            peer: [1; 32],
            source: q.local.ip(),
            destination: q.peer.ip(),
            profile: Profile::Lan,
            review: [2; 32],
            measurement: [3; 32],
            observed_at: 1,
            expires_at: 100,
            outbound_bps: 1000,
            inbound_bps: 1000,
            rtt_micros: 10,
            link_up: true,
            revoked: false,
        }
    }

    #[test]
    fn linux_inventory_omits_tentative_addresses() {
        let inventory = linux_addresses(ADDR).unwrap();
        assert_eq!(inventory.interfaces.len(), 1);
        assert!(inventory.interfaces[0].up);
        assert_eq!(inventory.interfaces[0].addresses, vec![query().local.ip()]);
    }

    #[test]
    fn windows_import_sorts_and_rejects_duplicate_indexes() {
        let raw = br#"[{"id":2,"name":"Ethernet","mtu":1500,"up":true,
            "addresses":["192.168.10.1"]},{"id":1,"name":"Wi-Fi","mtu":1500,
            "up":false,"addresses":[]}]"#;
        let inventory = windows_addresses(raw).unwrap();
        assert_eq!(inventory.interfaces[0].id, 1);
        let dup = br#"[{"id":2,"name":"A","mtu":1500,"up":true,"addresses":[]},
            {"id":2,"name":"B","mtu":1500,"up":true,"addresses":[]}]"#;
        assert_eq!(windows_addresses(dup), Err(Error::Invalid));
    }

    #[test]
    fn route_rejects_wrong_interface_or_source() {
        let inventory = linux_addresses(ADDR).unwrap();
        let wrong = br#"[{"dst":"192.168.10.2","from":"192.168.10.3","dev":"eth0"}]"#;
        assert_eq!(
            linux_route(&inventory, wrong, query(), 10),
            Err(Error::Changed)
        );
        let wrong = br#"[{"dst":"192.168.10.2","from":"192.168.10.1","dev":"eth1"}]"#;
        assert_eq!(
            linux_route(&inventory, wrong, query(), 10),
            Err(Error::Missing)
        );
    }

    #[test]
    fn route_revalidation_rejects_stale_and_changed_observations() {
        let inventory = linux_addresses(ADDR).unwrap();
        let first = linux_route(&inventory, ROUTE, query(), 10).unwrap();
        let latest = linux_route(&inventory, ROUTE, query(), 11).unwrap();
        assert_eq!(
            first.revalidate(&latest, candidate(), query(), 12, 3),
            Ok(())
        );
        assert_eq!(
            first.revalidate(&latest, candidate(), query(), 14, 3),
            Err(Error::Stale)
        );
        let mut changed = inventory;
        changed.interfaces[0].mtu = 9000;
        let latest = linux_route(&changed, ROUTE, query(), 11).unwrap();
        assert_eq!(
            first.revalidate(&latest, candidate(), query(), 12, 3),
            Err(Error::Changed)
        );
    }

    #[test]
    fn rejects_oversized_and_down_capture() {
        assert_eq!(
            linux_addresses(&vec![0; MAX_CAPTURE_BYTES + 1]),
            Err(Error::Capacity)
        );
        let mut inventory = linux_addresses(ADDR).unwrap();
        inventory.interfaces[0].up = false;
        assert_eq!(
            linux_route(&inventory, ROUTE, query(), 10),
            Err(Error::Changed)
        );
    }
}
