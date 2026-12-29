//! Android / shared LAN mDNS lobby discovery & private interface enumeration.
#![allow(dead_code)]

use mdns_sd::{ServiceDaemon, ServiceEvent, ServiceInfo};
use retrobox_netplay::invite::{detect_lan_ipv4, is_allowed_lan_ip};
pub use retrobox_netplay::lobby::{parse_room_from_lookup, DiscoveredLanRoom, LanRoomMeta};
use std::collections::{BTreeSet, HashMap};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::{Duration, Instant};

const SERVICE_TYPE: &str = "_retrobox._udp.local.";
const BROWSE_WINDOW: Duration = Duration::from_millis(1200);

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
    #[cfg(not(unix))]
    let (phys, seen) = (Vec::<LanBindInterface>::new(), BTreeSet::<IpAddr>::new());
    #[cfg(unix)]
    let (phys, seen) = {
        let mut phys = Vec::<LanBindInterface>::new();
        let mut seen = BTreeSet::<IpAddr>::new();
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
        (phys, seen)
    };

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

/// Advertises a LAN-discoverable room endpoint and non-secret room metadata (`_retrobox._udp.local.`).
pub(crate) fn publish(meta: LanRoomMeta) -> Result<Listing, String> {
    if meta.addr.ip().is_loopback() || !is_allowed_lan_ip(meta.addr.ip()) || meta.addr.port() == 0 {
        return Err("Public LAN discovery requires a private LAN IPv4/ULA interface".into());
    }
    let daemon = ServiceDaemon::new().map_err(|e| format!("mDNS unavailable: {e}"))?;
    let instance = format!("rb-{:016x}", rand::random::<u64>());
    let host = format!("{instance}.local.");
    let owned_pairs = meta.txt_pairs(&instance);
    let props: Vec<(&str, &str)> = owned_pairs
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    let info = ServiceInfo::new(
        SERVICE_TYPE,
        &instance,
        &host,
        meta.addr.ip(),
        meta.addr.port(),
        &props[..],
    )
    .map_err(|e| format!("mDNS record invalid: {e}"))?;
    let fullname = info.get_fullname().to_owned();
    daemon
        .register(info)
        .map_err(|e| format!("mDNS publish failed: {e}"))?;
    Ok(Listing { daemon, fullname })
}

pub(crate) fn browse() -> Result<Vec<DiscoveredLanRoom>, String> {
    let daemon = ServiceDaemon::new().map_err(|e| format!("mDNS unavailable: {e}"))?;
    let receiver = daemon
        .browse(SERVICE_TYPE)
        .map_err(|e| format!("mDNS browse failed: {e}"))?;
    let deadline = Instant::now() + BROWSE_WINDOW;
    let mut rooms: HashMap<String, DiscoveredLanRoom> = HashMap::new();
    while let Some(wait) = deadline.checked_duration_since(Instant::now()) {
        let Ok(event) = receiver.recv_timeout(wait) else {
            break;
        };
        match event {
            ServiceEvent::ServiceResolved(info) => {
                let fullname = info.get_fullname().to_owned();
                if let Some(ip) = info
                    .get_addresses()
                    .iter()
                    .map(|scoped| scoped.to_ip_addr())
                    .filter(|ip| {
                        !ip.is_loopback()
                            && is_allowed_lan_ip(*ip)
                            && !matches!(ip, IpAddr::V6(v) if v.is_unicast_link_local())
                    })
                    .min_by_key(|ip| !ip.is_ipv4())
                {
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
    let _ = daemon.stop_browse(SERVICE_TYPE);
    let _ = daemon.shutdown();
    let mut list: Vec<DiscoveredLanRoom> = rooms.into_values().collect();
    list.sort_by(|a, b| {
        a.game_title
            .cmp(&b.game_title)
            .then_with(|| a.host_name.cmp(&b.host_name))
            .then_with(|| a.endpoint.to_string().cmp(&b.endpoint.to_string()))
    });
    list.dedup_by(|a, b| a.endpoint == b.endpoint && a.room_id == b.room_id);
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
        let make = |addr| LanRoomMeta {
            addr,
            host_name: "Android".into(),
            game_title: "Contra".into(),
            platform: "NES".into(),
            core_label: "FCEUmm".into(),
            cert_fp: [0x33; 32],
        };
        assert!(publish(make("192.0.2.5:4567".parse().unwrap())).is_err());
        assert!(publish(make("127.0.0.1:4567".parse().unwrap())).is_err());
    }
}
