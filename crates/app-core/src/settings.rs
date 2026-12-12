use deckcast_protocol::{
    AppMode, QualityPreset, ScalingMode, StreamConfig, DEFAULT_CONTROL_PORT,
};
use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppSettings {
    pub device_id: String,
    pub device_name: String,
    pub dark_mode: bool,
    pub mode: AppMode,
    pub control_port: u16,
    pub pin_required: bool,
    pub stream_config: StreamConfig,
    pub scaling_mode: ScalingMode,
    pub show_hud: bool,
    pub audio_muted: bool,
    pub audio_volume: f32,
    pub last_manual_host: String,
}

impl Default for AppSettings {
    fn default() -> Self {
        let host_name = hostname::get()
            .ok()
            .and_then(|s| s.into_string().ok())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "DeckCast-Node".into());

        let mut stream_config = StreamConfig::default();
        QualityPreset::Balanced.apply_to(&mut stream_config);

        Self {
            device_id: Uuid::new_v4().to_string(),
            device_name: host_name,
            dark_mode: true,
            mode: AppMode::Host,
            control_port: DEFAULT_CONTROL_PORT,
            pin_required: true,
            stream_config,
            scaling_mode: ScalingMode::Fit,
            show_hud: true,
            audio_muted: false,
            audio_volume: 1.0,
            last_manual_host: String::new(),
        }
    }
}

impl AppSettings {
    pub fn config_path() -> PathBuf {
        if let Some(proj) = ProjectDirs::from("dev", "deckcast", "DeckCast") {
            proj.config_dir().join("settings.json")
        } else {
            PathBuf::from(".deckcast-settings.json")
        }
    }

    pub fn load() -> Self {
        let path = Self::config_path();
        if let Ok(bytes) = std::fs::read(&path) {
            if let Ok(mut cfg) = serde_json::from_slice::<Self>(&bytes) {
                // Migrate legacy v0.1.0 port 53317 (collides with LocalSend) to 54717
                if cfg.control_port == 53317 {
                    cfg.control_port = DEFAULT_CONTROL_PORT;
                    let _ = cfg.save();
                }
                return cfg;
            }
        }
        let default = Self::default();
        let _ = default.save();
        default
    }

    pub fn save(&self) -> anyhow::Result<()> {
        let path = Self::config_path();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_vec_pretty(self)?;
        std::fs::write(path, json)?;
        Ok(())
    }
}
