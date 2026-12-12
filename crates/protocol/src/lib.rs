pub mod config;
pub mod framing;
pub mod messages;
pub mod pairing;

pub use config::*;
pub use framing::*;
pub use messages::*;
pub use pairing::*;

pub const PROTOCOL_VERSION: u16 = 1;
pub const DEFAULT_CONTROL_PORT: u16 = 54717;
pub const DEFAULT_VIDEO_PORT: u16 = 54718;
pub const DEFAULT_AUDIO_PORT: u16 = 54719;
pub const MDNS_SERVICE_TYPE: &str = "_deckcast._tcp.local.";
