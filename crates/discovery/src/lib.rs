pub mod interfaces;
pub mod mdns;
pub mod qr;

pub use interfaces::{
    classify_interface, list_network_interfaces, pick_best_peer_ip, select_best_interface,
    NetworkInterfaceInfo,
};
pub use mdns::{DiscoveredDevice, DiscoveryError, DiscoveryService, LocalServiceAnnouncement};
pub use qr::{generate_qr_matrix, render_qr_ascii, QrMatrix};
