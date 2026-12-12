use crate::config::{AppMode, DisplayMode, StreamConfig, VideoCodec};
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ProtocolError {
    #[error("serialization error: {0}")]
    Serde(#[from] serde_json::Error),
    #[error("message too large ({0} bytes)")]
    MessageTooLarge(usize),
    #[error("invalid packet header")]
    InvalidHeader,
    #[error("invalid connection URI: {0}")]
    InvalidUri(String),
}

pub const MAX_CONTROL_FRAME_BYTES: usize = 256 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct DeviceCapabilities {
    pub hw_encoders: Vec<String>,
    pub hw_decoders: Vec<String>,
    pub supports_virtual_display: bool,
    pub supports_audio: bool,
    pub supports_input_forwarding: bool,
    pub session_type: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MouseButton {
    Left,
    Right,
    Middle,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "input_kind", rename_all = "snake_case")]
pub enum RemoteInputEvent {
    /// Normalized pointer coordinates in [0.0, 1.0] relative to host video viewport.
    MouseMove { x_norm: f32, y_norm: f32 },
    MouseButton { button: MouseButton, pressed: bool },
    MouseScroll { dx: f32, dy: f32 },
    Key { key_name: String, pressed: bool },
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct StreamStats {
    pub fps: f32,
    pub e2e_latency_ms: f32,
    pub rtt_ms: f32,
    pub bitrate_mbps: f32,
    pub width: u32,
    pub height: u32,
    pub codec_label: String,
    pub hw_accelerated: bool,
    pub packet_loss_pct: f32,
    pub frames_decoded: u64,
    pub frames_dropped: u64,
    pub audio_active: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ControlMessage {
    Hello {
        protocol_version: u16,
        device_id: String,
        device_name: String,
        os: String,
        role: AppMode,
        capabilities: DeviceCapabilities,
    },
    PairChallenge {
        nonce_hex: String,
        pin_required: bool,
    },
    PairResponse {
        response_hex: String,
    },
    PairResult {
        accepted: bool,
        reason: Option<String>,
    },
    StartStream {
        config: StreamConfig,
        receiver_video_port: u16,
        receiver_audio_port: u16,
    },
    StreamStarted {
        actual_width: u32,
        actual_height: u32,
        actual_fps: u32,
        codec: VideoCodec,
        encoder_name: String,
        hw_accelerated: bool,
        display_mode_actual: DisplayMode,
        fallback_notice: Option<String>,
    },
    RequestKeyFrame,
    StopStream {
        reason: String,
    },
    AudioControl {
        muted: bool,
        volume: f32,
    },
    InputEvent(RemoteInputEvent),
    Ping {
        seq: u64,
        sent_at_us: u64,
    },
    Pong {
        seq: u64,
        sent_at_us: u64,
        responder_at_us: u64,
    },
    StatsReport(StreamStats),
    Error {
        code: String,
        message: String,
    },
}

impl ControlMessage {
    pub fn encode_framed(&self) -> Result<Vec<u8>, ProtocolError> {
        let payload = serde_json::to_vec(self)?;
        if payload.len() > MAX_CONTROL_FRAME_BYTES {
            return Err(ProtocolError::MessageTooLarge(payload.len()));
        }
        let len = payload.len() as u32;
        let mut out = Vec::with_capacity(4 + payload.len());
        out.extend_from_slice(&len.to_be_bytes());
        out.extend_from_slice(&payload);
        Ok(out)
    }

    pub fn decode_payload(payload: &[u8]) -> Result<Self, ProtocolError> {
        Ok(serde_json::from_slice(payload)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_control_message_framing() {
        let msg = ControlMessage::StartStream {
            config: StreamConfig::default(),
            receiver_video_port: 53318,
            receiver_audio_port: 53319,
        };
        let framed = msg.encode_framed().unwrap();
        let len = u32::from_be_bytes(framed[0..4].try_into().unwrap()) as usize;
        assert_eq!(len, framed.len() - 4);
        let decoded = ControlMessage::decode_payload(&framed[4..]).unwrap();
        match decoded {
            ControlMessage::StartStream {
                receiver_video_port,
                receiver_audio_port,
                ..
            } => {
                assert_eq!(receiver_video_port, 53318);
                assert_eq!(receiver_audio_port, 53319);
            }
            other => panic!("unexpected variant: {other:?}"),
        }
    }
}
