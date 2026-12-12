use crate::control::{recv_control_msg, send_control_msg};
use anyhow::{Context, Result};
use deckcast_display_manager::{create_display_manager, ExtendedDisplayOutcome};
use deckcast_input_bridge::create_input_injector;
use deckcast_media_engine::{
    now_unix_us, AudioSenderHandle, DiagnosticReport, VideoSenderHandle,
};
use deckcast_protocol::{
    generate_nonce_hex, verify_pin_proof, AppMode, ControlMessage, DisplayMode, StreamStats,
    PROTOCOL_VERSION,
};
use std::net::SocketAddr;
use std::sync::{Arc, RwLock};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tracing::{debug, info, warn};

#[derive(Debug, Clone)]
pub struct HostConfig {
    pub device_id: String,
    pub device_name: String,
    pub bind_port: u16,
    pub pin: Option<String>,
    pub allow_remote_input: bool,
    pub force_test_pattern: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostState {
    Idle,
    Listening {
        port: u16,
    },
    Streaming {
        peer_name: String,
        peer_ip: String,
        encoder_name: String,
        hw_accelerated: bool,
        display_mode: DisplayMode,
        fallback_notice: Option<String>,
    },
    Error(String),
}

pub struct HostHandle {
    pub bound_port: u16,
    pub state: Arc<RwLock<HostState>>,
    stop_tx: Option<oneshot::Sender<()>>,
}

async fn bind_with_fallback(preferred_port: u16) -> Result<TcpListener> {
    if preferred_port == 0 {
        return TcpListener::bind("0.0.0.0:0")
            .await
            .context("failed to bind ephemeral Host TCP control port");
    }
    match TcpListener::bind(format!("0.0.0.0:{preferred_port}")).await {
        Ok(l) => Ok(l),
        Err(err) if err.kind() == std::io::ErrorKind::AddrInUse => {
            warn!("TCP port {preferred_port} is already in use; scanning for next free port...");
            for offset in 1..=20u16 {
                let candidate = preferred_port.saturating_add(offset);
                if let Ok(l) = TcpListener::bind(format!("0.0.0.0:{candidate}")).await {
                    info!("Bound DeckCast Host to fallback TCP port {candidate}");
                    return Ok(l);
                }
            }
            TcpListener::bind("0.0.0.0:0")
                .await
                .with_context(|| format!("port {preferred_port} in use and fallback bind failed"))
        }
        Err(err) => Err(err).with_context(|| {
            format!("failed to bind Host TCP control port {preferred_port}")
        }),
    }
}

impl HostHandle {
    pub async fn start(
        config: HostConfig,
        diag: DiagnosticReport,
        stats: Arc<RwLock<StreamStats>>,
    ) -> Result<Self> {
        let listener = bind_with_fallback(config.bind_port).await?;
        let bound_port = listener.local_addr()?.port();

        let state = Arc::new(RwLock::new(HostState::Listening { port: bound_port }));
        let state_bg = Arc::clone(&state);
        let (stop_tx, mut stop_rx) = oneshot::channel();

        info!("DeckCast Host listening on TCP :{bound_port}");

        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = &mut stop_rx => {
                        info!("Host server stopping");
                        if let Ok(mut s) = state_bg.write() {
                            *s = HostState::Idle;
                        }
                        break;
                    }
                    accept_res = listener.accept() => {
                        match accept_res {
                            Ok((stream, peer_addr)) => {
                                let _ = stream.set_nodelay(true);
                                info!("Incoming Receiver connection from {peer_addr}");
                                let res = handle_client_session(
                                    stream,
                                    peer_addr,
                                    &config,
                                    &diag,
                                    &state_bg,
                                    &stats,
                                    bound_port,
                                )
                                .await;
                                if let Err(e) = res {
                                    warn!("Host session ended ({peer_addr}): {e}");
                                }
                                if let Ok(mut s) = state_bg.write() {
                                    *s = HostState::Listening { port: bound_port };
                                }
                            }
                            Err(e) => {
                                warn!("Host accept error: {e}");
                                if let Ok(mut s) = state_bg.write() {
                                    *s = HostState::Error(e.to_string());
                                }
                            }
                        }
                    }
                }
            }
        });

        Ok(Self {
            bound_port,
            state,
            stop_tx: Some(stop_tx),
        })
    }

    pub fn current_state(&self) -> HostState {
        self.state
            .read()
            .map(|s| s.clone())
            .unwrap_or(HostState::Idle)
    }

    pub fn stop(&mut self) {
        if let Some(tx) = self.stop_tx.take() {
            let _ = tx.send(());
        }
    }
}

impl Drop for HostHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

async fn handle_client_session(
    mut stream: TcpStream,
    peer_addr: SocketAddr,
    config: &HostConfig,
    diag: &DiagnosticReport,
    state: &Arc<RwLock<HostState>>,
    stats: &Arc<RwLock<StreamStats>>,
    bound_port: u16,
) -> Result<()> {
    let mut display_mgr = create_display_manager();
    let (mut input_injector, input_status) = create_input_injector();
    debug!("Host input backend: {}", input_status.backend_name);

    // 1. Exchange Hello
    let peer_hello = recv_control_msg(&mut stream).await?;
    let peer_name = match peer_hello {
        ControlMessage::Hello { device_name, .. } => device_name,
        other => {
            let _ = send_control_msg(
                &mut stream,
                &ControlMessage::Error {
                    code: "unexpected_message".into(),
                    message: format!("Expected Hello, got {other:?}"),
                },
            )
            .await;
            return Ok(());
        }
    };

    send_control_msg(
        &mut stream,
        &ControlMessage::Hello {
            protocol_version: PROTOCOL_VERSION,
            device_id: config.device_id.clone(),
            device_name: config.device_name.clone(),
            os: diag.os_name.clone(),
            role: AppMode::Host,
            capabilities: diag.to_capabilities(display_mgr.supports_virtual_display()),
        },
    )
    .await?;

    // 2. Optional 6-digit PIN Pairing Challenge
    let nonce = generate_nonce_hex();
    let pin_required = config.pin.as_ref().is_some_and(|p| !p.is_empty());
    send_control_msg(
        &mut stream,
        &ControlMessage::PairChallenge {
            nonce_hex: nonce.clone(),
            pin_required,
        },
    )
    .await?;

    if pin_required {
        let resp = recv_control_msg(&mut stream).await?;
        let expected_pin = config.pin.as_deref().unwrap_or("");
        let accepted = match resp {
            ControlMessage::PairResponse { response_hex } => {
                verify_pin_proof(expected_pin, &nonce, &response_hex)
            }
            _ => false,
        };
        send_control_msg(
            &mut stream,
            &ControlMessage::PairResult {
                accepted,
                reason: if accepted {
                    None
                } else {
                    Some("Invalid 6-digit pairing PIN".into())
                },
            },
        )
        .await?;
        if !accepted {
            warn!("Rejected Receiver {peer_name} ({peer_addr}): invalid PIN");
            return Ok(());
        }
    } else {
        send_control_msg(
            &mut stream,
            &ControlMessage::PairResult {
                accepted: true,
                reason: None,
            },
        )
        .await?;
    }

    // 3. Control Loop (StartStream / Ping / InputEvent / StopStream)
    let mut video_sender: Option<VideoSenderHandle> = None;
    let mut audio_sender: Option<AudioSenderHandle> = None;
    let mut active_w = 1280u32;
    let mut active_h = 800u32;
    let mut input_allowed = config.allow_remote_input;

    loop {
        let msg = match recv_control_msg(&mut stream).await {
            Ok(m) => m,
            Err(_) => break,
        };

        match msg {
            ControlMessage::StartStream {
                config: mut stream_cfg,
                receiver_video_port,
                receiver_audio_port,
            } => {
                if config.force_test_pattern {
                    stream_cfg.use_test_pattern = true;
                }
                // Stop previous pipelines if restarting
                drop(video_sender.take());
                drop(audio_sender.take());
                display_mgr.teardown_virtual_display();

                let mut actual_mode = stream_cfg.display_mode;
                let mut fallback_notice = None;
                let mut capture_offset = (0i32, 0i32);

                if stream_cfg.display_mode == DisplayMode::Extend && !stream_cfg.use_test_pattern {
                    match display_mgr.prepare_extended_display(
                        stream_cfg.width,
                        stream_cfg.height,
                        stream_cfg.fps,
                    ) {
                        ExtendedDisplayOutcome::Created(handle) => {
                            capture_offset = (handle.offset_x, handle.offset_y);
                            actual_mode = DisplayMode::Extend;
                        }
                        ExtendedDisplayOutcome::FallbackToMirror {
                            display_mode,
                            reason,
                        } => {
                            actual_mode = display_mode;
                            fallback_notice = Some(reason);
                        }
                    }
                }

                let video_target = SocketAddr::new(peer_addr.ip(), receiver_video_port);
                let sender = VideoSenderHandle::start(
                    video_target,
                    stream_cfg.clone(),
                    diag,
                    capture_offset,
                    Arc::clone(stats),
                )
                .await?;

                let encoder_name = sender.info.encoder_label.clone();
                let hw_accelerated = sender.info.hw_accelerated;
                active_w = sender.info.actual_width;
                active_h = sender.info.actual_height;
                let actual_fps = sender.info.actual_fps;
                input_allowed = config.allow_remote_input && stream_cfg.input_forwarding_enabled;

                if stream_cfg.audio_enabled && receiver_audio_port > 0 {
                    let audio_target = SocketAddr::new(peer_addr.ip(), receiver_audio_port);
                    match AudioSenderHandle::start(audio_target, stream_cfg.use_test_pattern).await {
                        Ok(a) => audio_sender = Some(a),
                        Err(e) => warn!("Audio sender unavailable: {e}"),
                    }
                }

                send_control_msg(
                    &mut stream,
                    &ControlMessage::StreamStarted {
                        actual_width: active_w,
                        actual_height: active_h,
                        actual_fps,
                        codec: stream_cfg.codec,
                        encoder_name: encoder_name.clone(),
                        hw_accelerated,
                        display_mode_actual: actual_mode,
                        fallback_notice: fallback_notice.clone(),
                    },
                )
                .await?;

                video_sender = Some(sender);

                if let Ok(mut s) = state.write() {
                    *s = HostState::Streaming {
                        peer_name: peer_name.clone(),
                        peer_ip: peer_addr.ip().to_string(),
                        encoder_name,
                        hw_accelerated,
                        display_mode: actual_mode,
                        fallback_notice,
                    };
                }
            }
            ControlMessage::Ping { seq, sent_at_us } => {
                send_control_msg(
                    &mut stream,
                    &ControlMessage::Pong {
                        seq,
                        sent_at_us,
                        responder_at_us: now_unix_us(),
                    },
                )
                .await?;
            }
            ControlMessage::InputEvent(ev) => {
                if input_allowed && input_injector.is_available() {
                    let _ = input_injector.inject(&ev, active_w, active_h);
                }
            }
            ControlMessage::StopStream { reason } => {
                info!("Receiver requested StopStream: {reason}");
                break;
            }
            _ => {}
        }
    }

    drop(video_sender);
    drop(audio_sender);
    display_mgr.teardown_virtual_display();
    if let Ok(mut s) = state.write() {
        *s = HostState::Listening { port: bound_port };
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn bind_with_fallback_recovers_when_port_already_in_use() {
        let blocker = TcpListener::bind("0.0.0.0:0").await.unwrap();
        let busy_port = blocker.local_addr().unwrap().port();
        let fallback = bind_with_fallback(busy_port).await.unwrap();
        let actual_port = fallback.local_addr().unwrap().port();
        assert_ne!(actual_port, busy_port);
        drop(blocker);
    }
}
