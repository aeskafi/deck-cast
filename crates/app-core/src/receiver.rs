use crate::control::{recv_control_msg, send_control_msg};
use anyhow::{anyhow, Context, Result};
use deckcast_media_engine::{
    now_unix_us, AudioControlState, AudioReceiverHandle, DiagnosticReport, LatestFrameSlot,
    VideoReceiverHandle,
};
use deckcast_protocol::{
    compute_pin_proof, AppMode, ControlMessage, DisplayMode, RemoteInputEvent, StreamConfig,
    StreamStats, PROTOCOL_VERSION,
};
use std::sync::{Arc, RwLock};
use std::time::Duration;
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tracing::{info, warn};

#[derive(Debug, Clone)]
pub struct ReceiverConnectParams {
    pub device_id: String,
    pub device_name: String,
    pub host: String,
    pub port: u16,
    pub pin: Option<String>,
    pub stream_config: StreamConfig,
    pub headless_audio: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReceiverState {
    Idle,
    Connecting,
    Streaming {
        host_name: String,
        host_addr: String,
        encoder_name: String,
        decoder_name: String,
        hw_encode: bool,
        hw_decode: bool,
        display_mode: DisplayMode,
        fallback_notice: Option<String>,
    },
    Error(String),
}

pub struct ReceiverHandle {
    pub state: Arc<RwLock<ReceiverState>>,
    cmd_tx: mpsc::UnboundedSender<ControlMessage>,
    audio_control: AudioControlState,
    _video_rx: Option<VideoReceiverHandle>,
    _audio_rx: Option<AudioReceiverHandle>,
    task_handle: Option<tokio::task::JoinHandle<()>>,
}

impl ReceiverHandle {
    pub async fn connect(
        params: ReceiverConnectParams,
        diag: DiagnosticReport,
        frame_slot: LatestFrameSlot,
        stats: Arc<RwLock<StreamStats>>,
        audio_control: AudioControlState,
    ) -> Result<Self> {
        let addr = format!("{}:{}", params.host, params.port);
        let mut stream = tokio::time::timeout(Duration::from_secs(5), TcpStream::connect(&addr))
            .await
            .context("connection timed out")?
            .with_context(|| format!("failed to connect to DeckCast Host at {addr}"))?;
        let _ = stream.set_nodelay(true);

        // 1. Hello exchange
        send_control_msg(
            &mut stream,
            &ControlMessage::Hello {
                protocol_version: PROTOCOL_VERSION,
                device_id: params.device_id.clone(),
                device_name: params.device_name.clone(),
                os: diag.os_name.clone(),
                role: AppMode::Receiver,
                capabilities: diag.to_capabilities(false),
            },
        )
        .await?;

        let host_name = match recv_control_msg(&mut stream).await? {
            ControlMessage::Hello { device_name, .. } => device_name,
            ControlMessage::Error { message, .. } => return Err(anyhow!(message)),
            other => return Err(anyhow!("unexpected handshake message: {other:?}")),
        };

        // 2. Pairing challenge
        let (nonce_hex, pin_required) = match recv_control_msg(&mut stream).await? {
            ControlMessage::PairChallenge {
                nonce_hex,
                pin_required,
            } => (nonce_hex, pin_required),
            other => return Err(anyhow!("expected PairChallenge, got {other:?}")),
        };

        if pin_required {
            let pin = params
                .pin
                .as_deref()
                .filter(|p| !p.trim().is_empty())
                .ok_or_else(|| anyhow!("Host requires a 6-digit pairing PIN"))?;
            let proof = compute_pin_proof(pin, &nonce_hex);
            send_control_msg(
                &mut stream,
                &ControlMessage::PairResponse {
                    response_hex: proof,
                },
            )
            .await?;
        }

        match recv_control_msg(&mut stream).await? {
            ControlMessage::PairResult { accepted: true, .. } => {}
            ControlMessage::PairResult {
                accepted: false,
                reason,
            } => {
                return Err(anyhow!(
                    "{}",
                    reason.unwrap_or_else(|| "Pairing rejected by Host".into())
                ));
            }
            other => return Err(anyhow!("expected PairResult, got {other:?}")),
        }

        // 3. Bind predictable UDP video & audio ports (54718/54719, falling back to ephemeral :0 if busy)
        let video_rx = match VideoReceiverHandle::start(
            deckcast_protocol::DEFAULT_VIDEO_PORT,
            params.stream_config.width,
            params.stream_config.height,
            params.stream_config.codec,
            &diag,
            frame_slot.clone(),
            Arc::clone(&stats),
            audio_control.clone(),
        )
        .await
        {
            Ok(v) => v,
            Err(_) => {
                VideoReceiverHandle::start(
                    0,
                    params.stream_config.width,
                    params.stream_config.height,
                    params.stream_config.codec,
                    &diag,
                    frame_slot,
                    Arc::clone(&stats),
                    audio_control.clone(),
                )
                .await?
            }
        };

        let audio_rx = if params.stream_config.audio_enabled {
            match AudioReceiverHandle::start(
                deckcast_protocol::DEFAULT_AUDIO_PORT,
                audio_control.clone(),
                params.headless_audio,
            )
            .await
            {
                Ok(a) => Some(a),
                Err(_) => Some(
                    AudioReceiverHandle::start(0, audio_control.clone(), params.headless_audio)
                        .await?,
                ),
            }
        } else {
            None
        };

        let rx_video_port = video_rx.local_port;
        let rx_audio_port = audio_rx.as_ref().map_or(0, |a| a.local_port);

        send_control_msg(
            &mut stream,
            &ControlMessage::StartStream {
                config: params.stream_config.clone(),
                receiver_video_port: rx_video_port,
                receiver_audio_port: rx_audio_port,
            },
        )
        .await?;

        let (encoder_name, hw_encode, display_mode, fallback_notice) =
            match recv_control_msg(&mut stream).await? {
                ControlMessage::StreamStarted {
                    encoder_name,
                    hw_accelerated,
                    display_mode_actual,
                    fallback_notice,
                    ..
                } => (encoder_name, hw_accelerated, display_mode_actual, fallback_notice),
                ControlMessage::Error { message, .. } => return Err(anyhow!(message)),
                other => return Err(anyhow!("expected StreamStarted, got {other:?}")),
            };

        let decoder_name = video_rx.decoder_label.clone();
        let hw_decode = video_rx.hw_accelerated;

        let state = Arc::new(RwLock::new(ReceiverState::Streaming {
            host_name: host_name.clone(),
            host_addr: addr.clone(),
            encoder_name: encoder_name.clone(),
            decoder_name: decoder_name.clone(),
            hw_encode,
            hw_decode,
            display_mode,
            fallback_notice,
        }));

        info!(
            "Receiver streaming from {host_name} ({addr}) | Enc: {encoder_name} | Dec: {decoder_name}"
        );

        let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel::<ControlMessage>();
        let state_bg = Arc::clone(&state);
        let stats_bg = Arc::clone(&stats);

        let (mut tcp_reader, mut tcp_writer) = stream.into_split();

        let task_handle = tokio::spawn(async move {
            let mut ping_interval = tokio::time::interval(Duration::from_secs(1));
            let mut seq = 1u64;

            loop {
                tokio::select! {
                    _ = ping_interval.tick() => {
                        let ping = ControlMessage::Ping {
                            seq,
                            sent_at_us: now_unix_us(),
                        };
                        seq += 1;
                        if send_control_msg(&mut tcp_writer, &ping).await.is_err() {
                            break;
                        }
                    }
                    Some(outbound) = cmd_rx.recv() => {
                        let is_stop = matches!(outbound, ControlMessage::StopStream { .. });
                        if send_control_msg(&mut tcp_writer, &outbound).await.is_err() || is_stop {
                            break;
                        }
                    }
                    inbound = recv_control_msg(&mut tcp_reader) => {
                        match inbound {
                            Ok(ControlMessage::Pong { sent_at_us, .. }) => {
                                let now = now_unix_us();
                                if now >= sent_at_us {
                                    let rtt_ms = (now - sent_at_us) as f32 / 1000.0;
                                    if let Ok(mut st) = stats_bg.write() {
                                        st.rtt_ms = rtt_ms;
                                    }
                                }
                            }
                            Ok(ControlMessage::StopStream { reason }) => {
                                warn!("Host stopped stream: {reason}");
                                break;
                            }
                            Ok(_) => {}
                            Err(_) => break,
                        }
                    }
                }
            }

            if let Ok(mut s) = state_bg.write() {
                *s = ReceiverState::Idle;
            }
        });

        Ok(Self {
            state,
            cmd_tx,
            audio_control,
            _video_rx: Some(video_rx),
            _audio_rx: audio_rx,
            task_handle: Some(task_handle),
        })
    }

    pub fn current_state(&self) -> ReceiverState {
        self.state
            .read()
            .map(|s| s.clone())
            .unwrap_or(ReceiverState::Idle)
    }

    pub fn send_input(&self, event: RemoteInputEvent) {
        let _ = self.cmd_tx.send(ControlMessage::InputEvent(event));
    }

    pub fn set_audio(&self, muted: bool, volume: f32) {
        self.audio_control.set_muted(muted);
        self.audio_control.set_volume(volume);
        let _ = self
            .cmd_tx
            .send(ControlMessage::AudioControl { muted, volume });
    }

    pub fn disconnect(&mut self) {
        let _ = self.cmd_tx.send(ControlMessage::StopStream {
            reason: "User disconnected".into(),
        });
        if let Some(mut v) = self._video_rx.take() {
            v.stop();
        }
        if let Some(mut a) = self._audio_rx.take() {
            a.stop();
        }
        if let Some(h) = self.task_handle.take() {
            h.abort();
        }
        if let Ok(mut s) = self.state.write() {
            *s = ReceiverState::Idle;
        }
    }
}

impl Drop for ReceiverHandle {
    fn drop(&mut self) {
        self.disconnect();
    }
}
