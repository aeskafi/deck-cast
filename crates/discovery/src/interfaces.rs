use deckcast_protocol::InterfaceKind;
use serde::{Deserialize, Serialize};
use std::net::Ipv4Addr;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct NetworkInterfaceInfo {
    pub name: String,
    pub ip: Ipv4Addr,
    pub prefix_len: u8,
    pub kind: InterfaceKind,
    pub speed_mbps: Option<u32>,
}

impl NetworkInterfaceInfo {
    pub fn sort_key(&self) -> (u8, std::cmp::Reverse<u32>, String) {
        (
            self.kind.latency_rank(),
            std::cmp::Reverse(self.speed_mbps.unwrap_or(0)),
            self.name.clone(),
        )
    }

    pub fn subnet_matches(&self, other: Ipv4Addr) -> bool {
        if self.prefix_len == 0 || self.prefix_len > 32 {
            return false;
        }
        let mask = u32::MAX.checked_shl(32 - self.prefix_len as u32).unwrap_or(0);
        (u32::from(self.ip) & mask) == (u32::from(other) & mask)
    }
}

pub fn classify_interface(name: &str, ip: Ipv4Addr) -> InterfaceKind {
    let lower = name.to_ascii_lowercase();
    if ip.is_loopback() || lower == "lo" || lower.starts_with("lo") {
        return InterfaceKind::Loopback;
    }

    // Virtual / container / tunnel interfaces get lowest preference.
    if lower.starts_with("docker")
        || lower.starts_with("br-")
        || lower.starts_with("veth")
        || lower.starts_with("virbr")
        || lower.starts_with("tun")
        || lower.starts_with("tap")
        || lower.starts_with("wg")
        || lower.starts_with("tailscale")
        || lower.starts_with("zt")
        || lower.starts_with("utun")
    {
        return InterfaceKind::Virtual;
    }

    // USB-C networking / RNDIS / CDC-ECM / NCM interfaces (e.g. usb0, enp0s20f0u1, enx...)
    if lower.starts_with("usb")
        || lower.starts_with("rndis")
        || (lower.starts_with("enp") && lower.contains('u'))
        || is_linux_usb_net_interface(name)
    {
        return InterfaceKind::UsbEthernet;
    }

    if lower.starts_with("wl")
        || lower.starts_with("wi-fi")
        || lower.starts_with("wifi")
        || lower.starts_with("ath")
        || is_linux_wireless_interface(name)
    {
        return InterfaceKind::Wifi;
    }

    if lower.starts_with("eth")
        || lower.starts_with("en")
        || lower.starts_with("em")
        || lower.starts_with("eno")
        || lower.starts_with("ens")
    {
        return InterfaceKind::Ethernet;
    }

    InterfaceKind::Other
}

#[cfg(target_os = "linux")]
fn is_linux_wireless_interface(name: &str) -> bool {
    std::path::Path::new(&format!("/sys/class/net/{name}/wireless")).exists()
}

#[cfg(not(target_os = "linux"))]
fn is_linux_wireless_interface(_name: &str) -> bool {
    false
}

#[cfg(target_os = "linux")]
fn is_linux_usb_net_interface(name: &str) -> bool {
    let path = format!("/sys/class/net/{name}/device/subsystem");
    if let Ok(target) = std::fs::read_link(path) {
        if let Some(subsys) = target.file_name().and_then(|s| s.to_str()) {
            return subsys == "usb";
        }
    }
    false
}

#[cfg(not(target_os = "linux"))]
fn is_linux_usb_net_interface(_name: &str) -> bool {
    false
}

#[cfg(target_os = "linux")]
fn read_link_speed_mbps(name: &str) -> Option<u32> {
    let raw = std::fs::read_to_string(format!("/sys/class/net/{name}/speed")).ok()?;
    let val: i32 = raw.trim().parse().ok()?;
    if val > 0 {
        Some(val as u32)
    } else {
        None
    }
}

#[cfg(not(target_os = "linux"))]
fn read_link_speed_mbps(_name: &str) -> Option<u32> {
    None
}

fn netmask_to_prefix_len(mask: Ipv4Addr) -> u8 {
    u32::from(mask).count_ones() as u8
}

/// Enumerate active IPv4 interfaces sorted by lowest expected latency first.
pub fn list_network_interfaces() -> Vec<NetworkInterfaceInfo> {
    let mut out = Vec::new();
    if let Ok(ifaces) = if_addrs::get_if_addrs() {
        for iface in ifaces {
            if let if_addrs::IfAddr::V4(v4) = iface.addr {
                let kind = classify_interface(&iface.name, v4.ip);
                let speed_mbps = read_link_speed_mbps(&iface.name);
                out.push(NetworkInterfaceInfo {
                    name: iface.name,
                    ip: v4.ip,
                    prefix_len: netmask_to_prefix_len(v4.netmask),
                    kind,
                    speed_mbps,
                });
            }
        }
    }
    out.sort_by_key(|i| i.sort_key());
    out
}

pub fn select_best_interface() -> Option<NetworkInterfaceInfo> {
    let all = list_network_interfaces();
    all.iter()
        .find(|i| i.kind != InterfaceKind::Loopback && i.kind != InterfaceKind::Virtual)
        .cloned()
        .or_else(|| all.into_iter().next())
}

/// Given a set of candidate IPv4 addresses advertised by a peer, prefer one sharing our
/// lowest-latency local subnet (e.g. direct USB-C Ethernet over Wi-Fi).
pub fn pick_best_peer_ip(
    local_ifaces: &[NetworkInterfaceInfo],
    peer_ips: &[Ipv4Addr],
) -> Option<(Ipv4Addr, InterfaceKind)> {
    let mut best: Option<(u8, Ipv4Addr, InterfaceKind)> = None;
    for &peer_ip in peer_ips {
        let mut matched_kind = InterfaceKind::Other;
        for iface in local_ifaces {
            if iface.subnet_matches(peer_ip) {
                matched_kind = iface.kind;
                break;
            }
        }
        let rank = matched_kind.latency_rank();
        match best {
            Some((best_rank, _, _)) if rank >= best_rank => {}
            _ => best = Some((rank, peer_ip, matched_kind)),
        }
    }
    best.map(|(_, ip, kind)| (ip, kind))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefers_usb_c_over_ethernet_over_wifi() {
        let locals = vec![
            NetworkInterfaceInfo {
                name: "usb0".into(),
                ip: Ipv4Addr::new(10, 42, 0, 1),
                prefix_len: 24,
                kind: InterfaceKind::UsbEthernet,
                speed_mbps: Some(1000),
            },
            NetworkInterfaceInfo {
                name: "wlan0".into(),
                ip: Ipv4Addr::new(192, 168, 1, 10),
                prefix_len: 24,
                kind: InterfaceKind::Wifi,
                speed_mbps: Some(866),
            },
        ];
        let peer_ips = vec![
            Ipv4Addr::new(192, 168, 1, 42),
            Ipv4Addr::new(10, 42, 0, 2),
        ];
        let (picked, kind) = pick_best_peer_ip(&locals, &peer_ips).unwrap();
        assert_eq!(picked, Ipv4Addr::new(10, 42, 0, 2));
        assert_eq!(kind, InterfaceKind::UsbEthernet);
    }

    #[test]
    fn classifies_common_linux_interfaces() {
        assert_eq!(
            classify_interface("usb0", Ipv4Addr::new(10, 42, 0, 1)),
            InterfaceKind::UsbEthernet
        );
        assert_eq!(
            classify_interface("enp0s20f0u2", Ipv4Addr::new(169, 254, 1, 2)),
            InterfaceKind::UsbEthernet
        );
        assert_eq!(
            classify_interface("eth0", Ipv4Addr::new(192, 168, 1, 5)),
            InterfaceKind::Ethernet
        );
        assert_eq!(
            classify_interface("wlan0", Ipv4Addr::new(192, 168, 1, 6)),
            InterfaceKind::Wifi
        );
        assert_eq!(
            classify_interface("docker0", Ipv4Addr::new(172, 17, 0, 1)),
            InterfaceKind::Virtual
        );
    }
}
