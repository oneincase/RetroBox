//! DNS-SD advertises endpoints only. Admission still requires an invitation or a
//! separately verified certificate fingerprint and manual approval.
use mdns_sd::{IfKind, ServiceDaemon, ServiceEvent, ServiceInfo};
use retrobox_netplay::{invite::is_allowed_lan_ip, PROTOCOL_MAJOR};
use std::{
    collections::BTreeSet,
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

pub(crate) fn publish(addr: SocketAddr) -> Result<Listing, String> {
    if !is_allowed_lan_ip(addr.ip()) || addr.port() == 0 {
        return Err("Invalid LAN endpoint".into());
    }
    let daemon = Daemon(ServiceDaemon::new().map_err(|e| e.to_string())?);
    daemon
        .0
        .disable_interface(IfKind::All)
        .map_err(|e| e.to_string())?;
    daemon
        .0
        .enable_interface(IfKind::Addr(addr.ip()))
        .map_err(|e| e.to_string())?;
    let id = format!("rb-{:016x}", rand::random::<u64>());
    let version = PROTOCOL_MAJOR.to_string();
    let props = [("v", version.as_str()), ("free", "1")];
    let service = ServiceInfo::new(
        SERVICE,
        &id,
        &format!("{id}.local."),
        addr.ip(),
        addr.port(),
        &props[..],
    )
    .map_err(|e| e.to_string())?;
    let name = service.get_fullname().to_owned();
    daemon.0.register(service).map_err(|e| e.to_string())?;
    Ok(Listing { daemon, name })
}

pub(crate) fn browse() -> Result<Vec<SocketAddr>, String> {
    let daemon = Daemon(ServiceDaemon::new().map_err(|e| e.to_string())?);
    let rx = daemon.0.browse(SERVICE).map_err(|e| e.to_string())?;
    let deadline = Instant::now() + Duration::from_millis(1800);
    let mut rooms = BTreeSet::new();
    let version = PROTOCOL_MAJOR.to_string();
    while Instant::now() < deadline && rooms.len() < 32 {
        let Ok(event) = rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) else {
            break;
        };
        if let ServiceEvent::ServiceResolved(info) = event {
            if info.get_property_val_str("v") != Some(version.as_str())
                || info.get_property_val_str("free") != Some("1")
                || info.get_port() == 0
            {
                continue;
            }
            for ip in info.get_addresses().iter().map(|a| a.to_ip_addr()) {
                if is_allowed_lan_ip(ip)
                    && !matches!(ip, std::net::IpAddr::V6(v) if v.is_unicast_link_local())
                {
                    rooms.insert(SocketAddr::new(ip, info.get_port()));
                    if rooms.len() == 32 {
                        break;
                    }
                }
            }
        }
    }
    Ok(rooms.into_iter().collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_non_lan_listing() {
        assert!(publish("192.0.2.5:4567".parse().unwrap()).is_err());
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
        let _listing = publish(addr).unwrap();
        assert!(browse().unwrap().contains(&addr));
    }
}
