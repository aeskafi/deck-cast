pub mod control;
pub mod host;
pub mod receiver;
pub mod settings;

pub use host::{HostConfig, HostHandle, HostState};
pub use receiver::{ReceiverConnectParams, ReceiverHandle, ReceiverState};
pub use settings::AppSettings;

#[cfg(test)]
mod tests {
    use super::*;
    use deckcast_media_engine::{run_system_diagnostics, AudioControlState, LatestFrameSlot};
    use deckcast_protocol::{StreamConfig, StreamStats};
    use std::sync::{Arc, RwLock};
    use std::time::{Duration, Instant};

    #[tokio::test]
    async fn full_host_receiver_pin_handshake_and_video_stream() {
        let diag = run_system_diagnostics();
        if !diag.ffmpeg_available {
            return;
        }

        let host_cfg = HostConfig {
            device_id: "test-host-1".into(),
            device_name: "TestSteamDeck".into(),
            bind_port: 0,
            pin: Some("424242".into()),
            allow_remote_input: false,
            force_test_pattern: true,
        };
        let host_stats = Arc::new(RwLock::new(StreamStats::default()));
        let mut host = HostHandle::start(host_cfg, diag.clone(), host_stats)
            .await
            .expect("host starts");
        let port = host.bound_port;

        // 1. Wrong PIN must be rejected
        let wrong_slot = LatestFrameSlot::new();
        let wrong_stats = Arc::new(RwLock::new(StreamStats::default()));
        let wrong_res = ReceiverHandle::connect(
            ReceiverConnectParams {
                device_id: "test-rx-wrong".into(),
                device_name: "TestDebian".into(),
                host: "127.0.0.1".into(),
                port,
                pin: Some("000000".into()),
                stream_config: StreamConfig {
                    width: 320,
                    height: 180,
                    fps: 30,
                    bitrate_kbps: 2000,
                    audio_enabled: false,
                    use_test_pattern: true,
                    ..StreamConfig::default()
                },
                headless_audio: true,
            },
            diag.clone(),
            wrong_slot,
            wrong_stats,
            AudioControlState::default(),
        )
        .await;
        assert!(wrong_res.is_err(), "wrong PIN should be rejected");

        // 2. Correct PIN succeeds and delivers decoded frames
        let rx_slot = LatestFrameSlot::new();
        let rx_stats = Arc::new(RwLock::new(StreamStats::default()));
        let mut rx = ReceiverHandle::connect(
            ReceiverConnectParams {
                device_id: "test-rx-ok".into(),
                device_name: "TestDebian".into(),
                host: "127.0.0.1".into(),
                port,
                pin: Some("424242".into()),
                stream_config: StreamConfig {
                    width: 320,
                    height: 180,
                    fps: 30,
                    bitrate_kbps: 2000,
                    audio_enabled: false,
                    use_test_pattern: true,
                    ..StreamConfig::default()
                },
                headless_audio: true,
            },
            diag,
            rx_slot.clone(),
            rx_stats.clone(),
            AudioControlState::default(),
        )
        .await
        .expect("receiver connects with valid PIN");

        let deadline = Instant::now() + Duration::from_secs(4);
        let mut last_gen = 0u64;
        let mut frames = 0u32;
        while Instant::now() < deadline && frames < 3 {
            if let Some(frame) = rx_slot.take_if_newer(&mut last_gen) {
                assert_eq!(frame.width, 320);
                assert_eq!(frame.height, 180);
                frames += 1;
            } else {
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        }

        rx.disconnect();
        host.stop();
        assert!(frames >= 3, "expected >=3 frames over full session, got {frames}");
    }
}
