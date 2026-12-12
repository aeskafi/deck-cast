use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AppMode {
    Host,
    Receiver,
}

impl AppMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            AppMode::Host => "host",
            AppMode::Receiver => "receiver",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DisplayMode {
    Mirror,
    Extend,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VideoCodec {
    H264,
    Hevc,
}

impl VideoCodec {
    pub fn display_name(&self) -> &'static str {
        match self {
            VideoCodec::H264 => "H.264",
            VideoCodec::Hevc => "HEVC (H.265)",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QualityPreset {
    Gaming,
    Balanced,
    DesktopCoding,
    Custom,
}

impl QualityPreset {
    pub fn label(&self) -> &'static str {
        match self {
            QualityPreset::Gaming => "Gaming (Ultra-Low Latency)",
            QualityPreset::Balanced => "Balanced",
            QualityPreset::DesktopCoding => "Desktop / Coding (Sharp Text)",
            QualityPreset::Custom => "Custom",
        }
    }

    pub fn apply_to(&self, cfg: &mut StreamConfig) {
        cfg.preset = *self;
        match self {
            QualityPreset::Gaming => {
                cfg.fps = 60;
                cfg.bitrate_kbps = 18_000;
                cfg.codec = VideoCodec::H264;
                cfg.gop_frames = 30;
            }
            QualityPreset::Balanced => {
                cfg.fps = 60;
                cfg.bitrate_kbps = 12_000;
                cfg.codec = VideoCodec::H264;
                cfg.gop_frames = 60;
            }
            QualityPreset::DesktopCoding => {
                cfg.fps = 60;
                cfg.bitrate_kbps = 28_000;
                cfg.codec = VideoCodec::H264;
                cfg.gop_frames = 60;
            }
            QualityPreset::Custom => {}
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScalingMode {
    Fit,
    Fill,
    Native1to1,
    Stretch,
}

impl ScalingMode {
    pub fn label(&self) -> &'static str {
        match self {
            ScalingMode::Fit => "Fit",
            ScalingMode::Fill => "Fill",
            ScalingMode::Native1to1 => "1:1",
            ScalingMode::Stretch => "Stretch",
        }
    }

    pub fn next(&self) -> Self {
        match self {
            ScalingMode::Fit => ScalingMode::Fill,
            ScalingMode::Fill => ScalingMode::Native1to1,
            ScalingMode::Native1to1 => ScalingMode::Stretch,
            ScalingMode::Stretch => ScalingMode::Fit,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InterfaceKind {
    UsbEthernet,
    Ethernet,
    Wifi,
    Other,
    Virtual,
    Loopback,
}

impl InterfaceKind {
    /// Lower score means lower expected latency and higher preference.
    pub fn latency_rank(&self) -> u8 {
        match self {
            InterfaceKind::UsbEthernet => 0,
            InterfaceKind::Ethernet => 1,
            InterfaceKind::Wifi => 2,
            InterfaceKind::Other => 3,
            InterfaceKind::Virtual => 4,
            InterfaceKind::Loopback => 5,
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            InterfaceKind::UsbEthernet => "USB-C Net",
            InterfaceKind::Ethernet => "Ethernet",
            InterfaceKind::Wifi => "Wi-Fi",
            InterfaceKind::Other => "Network",
            InterfaceKind::Virtual => "Virtual",
            InterfaceKind::Loopback => "Loopback",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StreamConfig {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub bitrate_kbps: u32,
    pub gop_frames: u32,
    pub codec: VideoCodec,
    pub display_mode: DisplayMode,
    pub preset: QualityPreset,
    pub audio_enabled: bool,
    pub input_forwarding_enabled: bool,
    pub use_test_pattern: bool,
}

impl Default for StreamConfig {
    fn default() -> Self {
        Self {
            width: 1280,
            height: 800,
            fps: 60,
            bitrate_kbps: 12_000,
            gop_frames: 60,
            codec: VideoCodec::H264,
            display_mode: DisplayMode::Mirror,
            preset: QualityPreset::Balanced,
            audio_enabled: true,
            input_forwarding_enabled: false,
            use_test_pattern: false,
        }
    }
}
