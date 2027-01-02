//! How devices find each other: by Bonjour, and where it does not come
//! through, by knocking at the same port of every address of this network.
//! iOS keeps Bonjour to itself: there the application looks and tells
//! `Remote::found`.
use std::{
    net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4, TcpStream},
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
    time::Duration,
};

/// How many addresses are knocked at once, and how long each may take.
const KNOCKS: usize = 32;
const KNOCK: Duration = Duration::from_millis(350);
/// Networks that reach no other device: of containers and virtual machines.
const VIRTUAL: [&str; 7] = ["docker", "br-", "veth", "virbr", "vmnet", "vbox", "podman"];

/// Whether an address can be of this very network: links with any other are
/// neither made nor taken.
pub(super) fn local(address: Ipv4Addr) -> bool {
    address.is_private() || address.is_link_local() || address.is_loopback()
}

/// Every address of the networks this device is in, but its own. Of a large
/// one, only the part nearest to it.
fn neighbours() -> Vec<Ipv4Addr> {
    let mut own = Vec::new();
    for interface in if_addrs::get_if_addrs().unwrap_or_default() {
        let name = interface.name.to_lowercase();
        if let IpAddr::V4(address) = interface.ip()
            && address.is_private()
            && !interface.is_p2p
            && !VIRTUAL.iter().any(|start| name.starts_with(start))
        {
            own.push(address);
        }
    }
    around(&own)
}

fn around(own: &[Ipv4Addr]) -> Vec<Ipv4Addr> {
    let mut blocks: Vec<[u8; 3]> = Vec::new();
    for address in own {
        let [a, b, c, _] = address.octets();
        if !blocks.contains(&[a, b, c]) && blocks.len() < 3 {
            blocks.push([a, b, c]);
        }
    }
    blocks
        .into_iter()
        .flat_map(|[a, b, c]| (1..=254).map(move |d| Ipv4Addr::new(a, b, c, d)))
        .filter(|address| !own.contains(address))
        .collect()
}

/// Knocks at `port` of the whole network; where somebody opens, `found` is
/// told. Takes a few seconds.
pub(super) fn sweep(port: u16, stop: &AtomicBool, found: impl Fn(SocketAddrV4) + Send + Sync) {
    let addresses = neighbours();
    let next = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..KNOCKS.min(addresses.len()) {
            let _ = std::thread::Builder::new()
                .name("vk-remote-knock".into())
                .stack_size(128 * 1024)
                .spawn_scoped(scope, || {
                    while let Some(address) = addresses.get(next.fetch_add(1, Ordering::Relaxed)) {
                        if stop.load(Ordering::Acquire) {
                            return;
                        }
                        let address = SocketAddrV4::new(*address, port);
                        if TcpStream::connect_timeout(&SocketAddr::V4(address), KNOCK).is_ok() {
                            found(address);
                        }
                    }
                });
        }
    });
}

/// The service type both the desktop and the phone tell about themselves.
#[cfg(not(target_os = "ios"))]
const SERVICE: &str = "_vkfast._tcp.local.";

/// Bonjour while it is wanted: this device is told about, others are heard.
#[cfg(not(target_os = "ios"))]
pub(super) struct Bonjour {
    daemon: mdns_sd::ServiceDaemon,
    /// This device's service.
    name: String,
}

#[cfg(not(target_os = "ios"))]
impl Bonjour {
    /// `found` gets a device's id, as it tells it, and its address.
    pub(super) fn start(
        id: &str,
        port: u16,
        found: impl Fn(&str, SocketAddrV4) + Send + 'static,
    ) -> Result<Self, mdns_sd::Error> {
        use mdns_sd::{IfKind, ServiceDaemon, ServiceEvent, ServiceInfo};
        let daemon = ServiceDaemon::new()?;
        let _ = daemon.disable_interface(IfKind::IPv6);
        // The id alone: the name is for those the link is open to.
        let host = format!("vkfast-{id}.local.");
        let service =
            ServiceInfo::new(SERVICE, id, &host, "", port, &[("id", id)][..])?.enable_addr_auto();
        let name = service.get_fullname().to_owned();
        daemon.register(service)?;
        let heard = daemon.browse(SERVICE)?;
        let own = id.to_owned();
        std::thread::Builder::new()
            .name("vk-remote-bonjour".into())
            .spawn(move || {
                // Ends when the daemon does.
                for event in heard.iter() {
                    let ServiceEvent::ServiceResolved(device) = event else {
                        continue;
                    };
                    let Some(id) = device.get_property_val_str("id") else {
                        continue;
                    };
                    if id == own {
                        continue;
                    }
                    for address in device.get_addresses_v4() {
                        found(id, SocketAddrV4::new(address, device.get_port()));
                    }
                }
            })
            .map_err(|_| mdns_sd::Error::Again)?;
        Ok(Self { daemon, name })
    }
}

#[cfg(not(target_os = "ios"))]
impl Drop for Bonjour {
    fn drop(&mut self) {
        // Both are asked for and not waited for.
        let _ = self.daemon.unregister(&self.name);
        let _ = self.daemon.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_network_is_knocked_at_once_and_never_at_this_device() {
        let own = [
            Ipv4Addr::new(192, 168, 1, 7),
            Ipv4Addr::new(192, 168, 1, 9),
            Ipv4Addr::new(10, 0, 3, 1),
        ];
        let addresses = around(&own);
        assert_eq!(addresses.len(), 252 + 253);
        assert!(own.iter().all(|address| !addresses.contains(address)));
        assert!(addresses.contains(&Ipv4Addr::new(10, 0, 3, 254)));
        assert!(around(&[]).is_empty());
    }

    /// Talks to the real network for a moment: run by hand.
    #[cfg(not(target_os = "ios"))]
    #[test]
    #[ignore = "uses the local network"]
    fn two_devices_find_each_other_by_bonjour() {
        let (sender, heard) = std::sync::mpsc::channel();
        let start = |id: &str, port| {
            let sender = sender.clone();
            Bonjour::start(id, port, move |id, address| {
                let _ = sender.send((id.to_owned(), address.port()));
            })
            .unwrap()
        };
        let _devices = (start("0123456789ab", 40_001), start("ba9876543210", 40_002));
        let mut found = std::collections::HashSet::new();
        while found.len() < 2 {
            found.insert(heard.recv_timeout(Duration::from_secs(10)).unwrap());
        }
        assert!(found.contains(&("0123456789ab".into(), 40_001)));
        assert!(found.contains(&("ba9876543210".into(), 40_002)));
    }

    #[test]
    fn only_addresses_of_a_local_network_are_talked_to() {
        for (address, allowed) in [
            ([192, 168, 0, 2], true),
            ([10, 1, 2, 3], true),
            ([172, 20, 10, 1], true),
            ([169, 254, 3, 4], true),
            ([8, 8, 8, 8], false),
            ([100, 64, 0, 1], false),
        ] {
            assert_eq!(local(address.into()), allowed, "{address:?}");
        }
    }
}
