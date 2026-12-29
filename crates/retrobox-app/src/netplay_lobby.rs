//! DNS-SD mDNS room discovery & announcement (`_retrobox._udp.local.`).
//! Admission still enforces QUIC TLS certificate pinning + offline invite or Path B 6-digit SAS approval.
use mdns_sd::{IfKind, ServiceDaemon, ServiceEvent, ServiceInfo};
use retrobox_netplay::invite::is_allowed_lan_ip;
pub use retrobox_netplay::lobby::{parse_room_from_lookup, DiscoveredLanRoom, LanRoomMeta};
use std::{
    collections::BTreeMap,
    net::SocketAddr,
    time::{Duration, Instant},
};

const SERVICE: &str = "_retrobox._udp.local.";

struct Daemon(ServiceDaemon);
impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.shutdown();
    }
}

pub(crate) struct Listing {
    daemon: Daemon,
    name: String,
}

impl Drop for Listing {
    fn drop(&mut self) {
        if let Ok(rx) = self.daemon.0.unregister(&self.name) {
            let _ = rx.recv_timeout(Duration::from_millis(300));
        }
    }
}

pub(crate) fn publish(meta: LanRoomMeta) -> Result<Listing, String> {
    if !is_allowed_lan_ip(meta.addr.ip()) || meta.addr.port() == 0 {
        return Err("Invalid LAN endpoint".into());
    }
    let daemon = Daemon(ServiceDaemon::new().map_err(|e| e.to_string())?);
    daemon
        .0
        .disable_interface(IfKind::All)
        .map_err(|e| e.to_string())?;
    daemon
        .0
        .enable_interface(IfKind::Addr(meta.addr.ip()))
        .map_err(|e| e.to_string())?;
    let id = format!("rb-{:016x}", rand::random::<u64>());
    let owned_pairs = meta.txt_pairs(&id);
    let props: Vec<(&str, &str)> = owned_pairs
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    let service = ServiceInfo::new(
        SERVICE,
        &id,
        &format!("{id}.local."),
        meta.addr.ip(),
        meta.addr.port(),
        &props[..],
    )
    .map_err(|e| e.to_string())?;
    let name = service.get_fullname().to_owned();
    daemon.0.register(service).map_err(|e| e.to_string())?;
    Ok(Listing { daemon, name })
}

pub(crate) fn browse() -> Result<Vec<DiscoveredLanRoom>, String> {
    let daemon = Daemon(ServiceDaemon::new().map_err(|e| e.to_string())?);
    let rx = daemon.0.browse(SERVICE).map_err(|e| e.to_string())?;
    let deadline = Instant::now() + Duration::from_millis(1400);
    let mut rooms: BTreeMap<String, DiscoveredLanRoom> = BTreeMap::new();
    while Instant::now() < deadline && rooms.len() < 32 {
        let Ok(event) = rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) else {
            break;
        };
        match event {
            ServiceEvent::ServiceResolved(info) => {
                let fullname = info.get_fullname().to_owned();
                let preferred_ip = info
                    .get_addresses()
                    .iter()
                    .map(|a| a.to_ip_addr())
                    .filter(|ip| {
                        is_allowed_lan_ip(*ip)
                            && !matches!(ip, std::net::IpAddr::V6(v) if v.is_unicast_link_local())
                    })
                    .min_by_key(|ip| (!ip.is_ipv4(), ip.is_loopback()));
                if let Some(ip) = preferred_ip {
                    let ep = SocketAddr::new(ip, info.get_port());
                    if let Some(room) =
                        parse_room_from_lookup(&fullname, ep, |k| info.get_property_val_str(k))
                    {
                        rooms.insert(fullname, room);
                    }
                }
            }
            ServiceEvent::ServiceRemoved(_, fullname) => {
                rooms.remove(&fullname);
            }
            _ => {}
        }
    }
    let _ = daemon.0.stop_browse(SERVICE);
    let mut out: Vec<DiscoveredLanRoom> = rooms.into_values().collect();
    out.sort_by(|a, b| {
        a.game_title
            .cmp(&b.game_title)
            .then_with(|| a.host_name.cmp(&b.host_name))
            .then_with(|| a.endpoint.to_string().cmp(&b.endpoint.to_string()))
    });
    out.dedup_by(|a, b| a.endpoint == b.endpoint && a.room_id == b.room_id);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_non_lan_listing() {
        let meta = LanRoomMeta {
            addr: "192.0.2.5:4567".parse().unwrap(),
            host_name: "Test".into(),
            game_title: "Test".into(),
            platform: "NES".into(),
            core_label: "FCEUmm".into(),
            cert_fp: [0x11; 32],
        };
        assert!(publish(meta).is_err());
    }

    #[test]
    #[ignore = "requires local multicast"]
    fn discover_public_room() {
        let ip = crate::netplay_session::list_lan_bind_candidates()
            .into_iter()
            .find(|i| i.ip.is_ipv4() && !i.ip.is_loopback())
            .expect("private LAN interface")
            .ip;
        let socket = std::net::UdpSocket::bind((ip, 0)).unwrap();
        let addr = socket.local_addr().unwrap();
        let meta = LanRoomMeta {
            addr,
            host_name: "TestHost".into(),
            game_title: "TestGame".into(),
            platform: "NES".into(),
            core_label: "FCEUmm".into(),
            cert_fp: [0x22; 32],
        };
        let _listing = publish(meta).unwrap();
        let found = browse().unwrap();
        assert!(found.iter().any(|r| r.endpoint == addr && r.game_title == "TestGame"));
    }
}
