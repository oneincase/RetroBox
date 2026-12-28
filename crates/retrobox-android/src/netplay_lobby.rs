//! Android / shared LAN mDNS lobby discovery & private interface enumeration.
#![allow(dead_code)]

use mdns_sd::{ServiceDaemon, ServiceEvent, ServiceInfo};
use retrobox_netplay::invite::{detect_lan_ipv4, is_allowed_lan_ip};
use std::collections::{BTreeSet, HashMap};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::{Duration, Instant};

const SERVICE_TYPE: &str = "_retrobox._udp.local.";
const BROWSE_WINDOW: Duration = Duration::from_millis(650);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LanBindInterface {
    pub label: String,
    pub ip: IpAddr,
}

fn is_virtual_or_tunnel_iface(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.starts_with("lo")
        || n.starts_with("utun")
        || n.starts_with("tun")
        || n.starts_with("tap")
        || n.starts_with("awdl")
        || n.starts_with("llw")
        || n.starts_with("anpi")
        || n.starts_with("bridge")
        || n.starts_with("docker")
        || n.starts_with("veth")
        || n.starts_with("vmnet")
        || n.starts_with("vboxnet")
        || n.starts_with("gif")
        || n.starts_with("stf")
        || n.starts_with("ap")
}

/// Enumerates local RFC1918/ULA LAN interfaces and loopback fallback (strictly filtered by `is_allowed_lan_ip`).
pub fn list_lan_bind_candidates() -> Vec<LanBindInterface> {
    let mut phys = Vec::<LanBindInterface>::new();
    let mut seen = BTreeSet::<IpAddr>::new();

    #[cfg(unix)]
    {
        use std::ffi::CStr;
        unsafe {
            let mut ptr: *mut libc::ifaddrs = std::ptr::null_mut();
            if libc::getifaddrs(&mut ptr) == 0 && !ptr.is_null() {
                let mut cur = ptr;
                while !cur.is_null() {
                    let ifa = &*cur;
                    let flags = ifa.ifa_flags as i32;
                    let is_up_running =
                        (flags & libc::IFF_UP) != 0 && (flags & libc::IFF_RUNNING) != 0;
                    if is_up_running && !ifa.ifa_addr.is_null() && !ifa.ifa_name.is_null() {
                        let name = CStr::from_ptr(ifa.ifa_name).to_string_lossy().into_owned();
                        if !is_virtual_or_tunnel_iface(&name) {
                            let family = i32::from((*ifa.ifa_addr).sa_family);
                            let ip_opt = if family == libc::AF_INET {
                                let sa = &*(ifa.ifa_addr as *const libc::sockaddr_in);
                                Some(IpAddr::V4(Ipv4Addr::from(u32::from_be(
                                    sa.sin_addr.s_addr,
                                ))))
                            } else if family == libc::AF_INET6 {
                                let sa = &*(ifa.ifa_addr as *const libc::sockaddr_in6);
                                let addr = std::net::Ipv6Addr::from(sa.sin6_addr.s6_addr);
                                if addr.is_unicast_link_local() {
                                    None
                                } else {
                                    Some(IpAddr::V6(addr))
                                }
                            } else {
                                None
                            };
                            if let Some(ip) = ip_opt {
                                if is_allowed_lan_ip(ip) && !ip.is_loopback() && seen.insert(ip) {
                                    phys.push(LanBindInterface {
                                        label: format!("{name} · {ip}"),
                                        ip,
                                    });
                                }
                            }
                        }
                    }
                    cur = ifa.ifa_next;
                }
                libc::freeifaddrs(ptr);
            }
        }
    }

    let mut out = Vec::<LanBindInterface>::new();
    let mut final_seen = BTreeSet::<IpAddr>::new();
    if let Some(def) = detect_lan_ipv4() {
        let ip = IpAddr::V4(def);
        if (phys.is_empty() || seen.contains(&ip)) && final_seen.insert(ip) {
            out.push(LanBindInterface {
                label: format!("Default LAN · {ip}"),
                ip,
            });
        }
    }
    for cand in phys {
        if final_seen.insert(cand.ip) {
            out.push(cand);
        }
    }

    let lo = IpAddr::V4(Ipv4Addr::LOCALHOST);
    if final_seen.insert(lo) {
        out.push(LanBindInterface {
            label: "Loopback · 127.0.0.1".into(),
            ip: lo,
        });
    }
    out
}

pub(crate) struct Listing {
    daemon: ServiceDaemon,
    fullname: String,
}

impl Drop for Listing {
    fn drop(&mut self) {
        let _ = self.daemon.unregister(&self.fullname);
        let _ = self.daemon.shutdown();
    }
}

/// Advertises only an opaque QUIC endpoint on the local Wi-Fi/LAN segment; no title, ROM hash, or invite token leaves the device.
pub(crate) fn publish(addr: SocketAddr) -> Result<Listing, String> {
    if addr.ip().is_loopback() || !is_allowed_lan_ip(addr.ip()) {
        return Err("Public LAN discovery requires a private LAN IPv4/ULA interface".into());
    }
    let daemon = ServiceDaemon::new().map_err(|e| format!("mDNS unavailable: {e}"))?;
    let instance = format!("retrobox-{}", addr.port());
    let host = format!("{instance}.local.");
    let props: [(&str, &str); 0] = [];
    let info = ServiceInfo::new(SERVICE_TYPE, &instance, &host, addr.ip(), addr.port(), &props[..])
        .map_err(|e| format!("mDNS record invalid: {e}"))?;
    let fullname = info.get_fullname().to_owned();
    daemon
        .register(info)
        .map_err(|e| format!("mDNS publish failed: {e}"))?;
    Ok(Listing { daemon, fullname })
}

pub(crate) fn browse() -> Result<Vec<SocketAddr>, String> {
    let daemon = ServiceDaemon::new().map_err(|e| format!("mDNS unavailable: {e}"))?;
    let receiver = daemon
        .browse(SERVICE_TYPE)
        .map_err(|e| format!("mDNS browse failed: {e}"))?;
    let deadline = Instant::now() + BROWSE_WINDOW;
    let mut rooms: HashMap<String, SocketAddr> = HashMap::new();
    while let Some(wait) = deadline.checked_duration_since(Instant::now()) {
        let Ok(event) = receiver.recv_timeout(wait) else {
            break;
        };
        match event {
            ServiceEvent::ServiceResolved(info) => {
                if let Some(ip) = info
                    .get_addresses()
                    .iter()
                    .map(|scoped| scoped.to_ip_addr())
                    .find(|ip| !ip.is_loopback() && is_allowed_lan_ip(*ip))
                {
                    rooms.insert(info.get_fullname().to_owned(), SocketAddr::new(ip, info.get_port()));
                }
            }
            ServiceEvent::ServiceRemoved(_, fullname) => {
                rooms.remove(&fullname);
            }
            _ => {}
        }
    }
    let _ = daemon.stop_browse(SERVICE_TYPE);
    let _ = daemon.shutdown();
    let mut list: Vec<SocketAddr> = rooms.into_values().collect();
    list.sort_by_key(|a| a.to_string());
    list.dedup();
    Ok(list)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lan_interfaces_list_is_non_empty_and_strictly_filtered() {
        let list = list_lan_bind_candidates();
        assert!(!list.is_empty());
        assert!(list.iter().any(|i| i.ip == IpAddr::V4(Ipv4Addr::LOCALHOST)));
        for item in &list {
            assert!(is_allowed_lan_ip(item.ip));
        }
    }

    #[test]
    fn rejects_non_lan_listing() {
        assert!(publish("192.0.2.5:4567".parse().unwrap()).is_err());
        assert!(publish("127.0.0.1:4567".parse().unwrap()).is_err());
    }
}
