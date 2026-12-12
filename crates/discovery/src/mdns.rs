use crate::interfaces::{list_network_interfaces, pick_best_peer_ip, select_best_interface};
use deckcast_protocol::{AppMode, InterfaceKind, MDNS_SERVICE_TYPE, PROTOCOL_VERSION};
use mdns_sd::{ServiceDaemon, ServiceEvent, ServiceInfo};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::net::Ipv4Addr;
use std::sync::{Arc, RwLock};
use thiserror::Error;
use tracing::{debug, info, warn};

#[derive(Debug, Error)]
pub enum DiscoveryError {
    #[error("mDNS error: {0}")]
    Mdns(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalServiceAnnouncement {
    pub device_id: String,
    pub device_name: String,
    pub os_label: String,
    pub mode: AppMode,
    pub control_port: u16,
    pub hw_encoder: String,
    pub pin_required: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoveredDevice {
    pub device_id: String,
    pub fullname: String,
    pub device_name: String,
    pub os_label: String,
    pub mode: AppMode,
    pub ip: Ipv4Addr,
    pub all_ips: Vec<Ipv4Addr>,
    pub port: u16,
    pub interface_kind: InterfaceKind,
    pub speed_mbps: Option<u32>,
    pub hw_encoder: String,
    pub pin_required: bool,
}

pub struct DiscoveryService {
    daemon: ServiceDaemon,
    peers: Arc<RwLock<HashMap<String, DiscoveredDevice>>>,
    registered_fullname: Arc<RwLock<Option<String>>>,
    local_device_id: String,
}

impl DiscoveryService {
    pub fn start(local_device_id: String) -> Result<Self, DiscoveryError> {
        let daemon = ServiceDaemon::new().map_err(|e| DiscoveryError::Mdns(e.to_string()))?;
        let peers: Arc<RwLock<HashMap<String, DiscoveredDevice>>> =
            Arc::new(RwLock::new(HashMap::new()));

        let receiver = daemon
            .browse(MDNS_SERVICE_TYPE)
            .map_err(|e| DiscoveryError::Mdns(e.to_string()))?;

        let peers_bg = Arc::clone(&peers);
        let own_id = local_device_id.clone();

        std::thread::Builder::new()
            .name("deckcast-mdns-browse".into())
            .spawn(move || {
                while let Ok(event) = receiver.recv() {
                    match event {
                        ServiceEvent::ServiceResolved(info) => {
                            let props = info.get_properties();
                            let device_id = props
                                .get_property_val_str("id")
                                .unwrap_or_else(|| info.get_fullname())
                                .to_string();

                            if device_id == own_id {
                                continue;
                            }

                            let all_ips: Vec<Ipv4Addr> = info
                                .get_addresses_v4()
                                .into_iter()
                                .copied()
                                .collect();
                            if all_ips.is_empty() {
                                continue;
                            }

                            let local_ifaces = list_network_interfaces();
                            let (best_ip, iface_kind) =
                                pick_best_peer_ip(&local_ifaces, &all_ips)
                                    .unwrap_or((all_ips[0], InterfaceKind::Other));

                            let mode = match props.get_property_val_str("mode") {
                                Some("host") => AppMode::Host,
                                _ => AppMode::Receiver,
                            };
                            let speed_mbps = props
                                .get_property_val_str("speed")
                                .and_then(|s| s.parse::<u32>().ok());
                            let pin_required = props
                                .get_property_val_str("pin")
                                .map(|s| s == "1" || s == "true")
                                .unwrap_or(false);

                            let dev = DiscoveredDevice {
                                device_id: device_id.clone(),
                                fullname: info.get_fullname().to_string(),
                                device_name: props
                                    .get_property_val_str("name")
                                    .unwrap_or_else(|| info.get_hostname().trim_end_matches('.'))
                                    .to_string(),
                                os_label: props
                                    .get_property_val_str("os")
                                    .unwrap_or("Linux")
                                    .to_string(),
                                mode,
                                ip: best_ip,
                                all_ips,
                                port: info.get_port(),
                                interface_kind: iface_kind,
                                speed_mbps,
                                hw_encoder: props
                                    .get_property_val_str("hw")
                                    .unwrap_or("Software")
                                    .to_string(),
                                pin_required,
                            };

                            debug!(
                                "mDNS discovered {} ({}) at {}:{} via {:?}",
                                dev.device_name, dev.device_id, dev.ip, dev.port, dev.interface_kind
                            );
                            if let Ok(mut guard) = peers_bg.write() {
                                guard.insert(device_id, dev);
                            }
                        }
                        ServiceEvent::ServiceRemoved(_, fullname) => {
                            if let Ok(mut guard) = peers_bg.write() {
                                guard.retain(|_, dev| dev.fullname != fullname);
                            }
                        }
                        _ => {}
                    }
                }
            })
            .map_err(|e| DiscoveryError::Mdns(e.to_string()))?;

        Ok(Self {
            daemon,
            peers,
            registered_fullname: Arc::new(RwLock::new(None)),
            local_device_id,
        })
    }

    pub fn announce(&self, info: &LocalServiceAnnouncement) -> Result<(), DiscoveryError> {
        self.unannounce();

        let best_iface = select_best_interface();
        let ip_list: Vec<Ipv4Addr> = list_network_interfaces()
            .into_iter()
            .filter(|i| i.kind != InterfaceKind::Loopback)
            .map(|i| i.ip)
            .collect();
        let ip_str = if let Some(ref b) = best_iface {
            b.ip.to_string()
        } else {
            "127.0.0.1".to_string()
        };

        let host_label = hostname::get()
            .ok()
            .and_then(|h| h.into_string().ok())
            .unwrap_or_else(|| "deckcast-node".into());
        let clean_host: String = host_label
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
            .collect();
        let host_fqdn = format!(
            "{}.local.",
            if clean_host.is_empty() {
                "deckcast"
            } else {
                &clean_host
            }
        );

        let short_id: String = info.device_id.chars().take(8).collect();
        let instance_name = format!("DeckCast-{short_id}");

        let mut props: HashMap<String, String> = HashMap::new();
        props.insert("id".into(), info.device_id.clone());
        props.insert("name".into(), info.device_name.clone());
        props.insert("os".into(), info.os_label.clone());
        props.insert("mode".into(), info.mode.as_str().into());
        props.insert("hw".into(), info.hw_encoder.clone());
        props.insert("pin".into(), if info.pin_required { "1" } else { "0" }.into());
        props.insert("ver".into(), PROTOCOL_VERSION.to_string());
        if let Some(ref b) = best_iface {
            props.insert("if".into(), b.kind.label().into());
            if let Some(spd) = b.speed_mbps {
                props.insert("speed".into(), spd.to_string());
            }
        }

        let ips_joined = if ip_list.is_empty() {
            ip_str
        } else {
            ip_list
                .iter()
                .map(|ip| ip.to_string())
                .collect::<Vec<_>>()
                .join(",")
        };

        let service_info = ServiceInfo::new(
            MDNS_SERVICE_TYPE,
            &instance_name,
            &host_fqdn,
            ips_joined.as_str(),
            info.control_port,
            Some(props),
        )
        .map_err(|e| DiscoveryError::Mdns(e.to_string()))?;

        let fullname = service_info.get_fullname().to_string();
        self.daemon
            .register(service_info)
            .map_err(|e| DiscoveryError::Mdns(e.to_string()))?;

        info!(
            "mDNS announced {} ({:?}) on port {} ({})",
            info.device_name, info.mode, info.control_port, ips_joined
        );
        if let Ok(mut guard) = self.registered_fullname.write() {
            *guard = Some(fullname);
        }
        Ok(())
    }

    pub fn unannounce(&self) {
        if let Ok(mut guard) = self.registered_fullname.write() {
            if let Some(fullname) = guard.take() {
                if let Err(e) = self.daemon.unregister(&fullname) {
                    warn!("failed to unregister mDNS service {fullname}: {e}");
                }
            }
        }
    }

    pub fn list_devices(&self) -> Vec<DiscoveredDevice> {
        let mut list: Vec<DiscoveredDevice> = self
            .peers
            .read()
            .map(|g| g.values().cloned().collect())
            .unwrap_or_default();
        list.sort_by_key(|d| (d.interface_kind.latency_rank(), d.device_name.clone()));
        list
    }

    pub fn local_device_id(&self) -> &str {
        &self.local_device_id
    }
}

impl Drop for DiscoveryService {
    fn drop(&mut self) {
        self.unannounce();
        let _ = self.daemon.shutdown();
    }
}
