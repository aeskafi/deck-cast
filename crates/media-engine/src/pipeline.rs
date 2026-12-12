use crate::audio::AudioControlState;
use crate::capture::{select_capture_backend, CaptureBackendKind, CaptureSelection};
use crate::codec::{select_decoder, select_encoder, AnnexBFrameSplitter};
use crate::diagnostics::DiagnosticReport;
use crate::portal::PortalScreenCastSession;
use crate::traits::{CaptureBackend, CodecBackend, DecodedVideoFrame, LatestFrameSlot, MediaTransport};
use crate::transport::UdpMediaTransport;
use anyhow::{Context, Result};
use deckcast_protocol::{
    DisplayMode, MediaPacketKind, StreamConfig, StreamStats, VideoCodec, FLAG_KEYFRAME,
};
use std::net::SocketAddr;
use std::process::Stdio;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::oneshot;
use tracing::{debug, info, warn};

pub fn now_unix_us() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_micros() as u64)
        .unwrap_or(0)
}

#[derive(Debug, Clone)]
pub struct VideoSenderStartResult {
    pub encoder_label: String,
    pub capture_label: String,
    pub hw_accelerated: bool,
    pub actual_width: u32,
    pub actual_height: u32,
    pub actual_fps: u32,
}

pub struct VideoSenderHandle {
    pub info: VideoSenderStartResult,
    stop_tx: Option<oneshot::Sender<()>>,
}

impl VideoSenderHandle {
    pub async fn start(
        target: SocketAddr,
        config: StreamConfig,
        diag: &DiagnosticReport,
        capture_offset: (i32, i32),
        stats_out: Arc<RwLock<StreamStats>>,
    ) -> Result<Self> {
        let mut capture = select_capture_backend(&config, diag, capture_offset.0, capture_offset.1);
        let encoder = select_encoder(config.codec, diag);
        let transport = UdpMediaTransport::bind("0.0.0.0:0").await?;

        // Acquire a real XDG ScreenCast Portal session when PipeWirePortal is chosen on Linux.
        // If unavailable or cancelled, degrade gracefully to X11/XWayland capture.
        #[cfg(target_os = "linux")]
        let mut portal_session: Option<PortalScreenCastSession> = None;
        #[cfg(not(target_os = "linux"))]
        let portal_session: Option<PortalScreenCastSession> = None;

        #[cfg(target_os = "linux")]
        if capture.kind == CaptureBackendKind::PipeWirePortal {
            let prefer_virtual = config.display_mode == DisplayMode::Extend;
            match tokio::time::timeout(
                Duration::from_secs(30),
                PortalScreenCastSession::acquire(prefer_virtual),
            )
            .await
            {
                Ok(Ok(sess)) => {
                    portal_session = Some(sess);
                }
                Ok(Err(e)) => {
                    warn!("XDG ScreenCast Portal unavailable ({e:#}); falling back to X11/XWayland capture");
                    if std::env::var("DISPLAY").is_ok() {
                        capture = CaptureSelection {
                            kind: CaptureBackendKind::X11Shm,
                            label: "X11 / XWayland Capture (Portal Fallback)".into(),
                            offset_x: capture_offset.0,
                            offset_y: capture_offset.1,
                        };
                    } else {
                        return Err(e).context("ScreenCast Portal failed and no X11 DISPLAY is set");
                    }
                }
                Err(_) => {
                    warn!("XDG ScreenCast Portal timed out; falling back to X11/XWayland capture");
                    if std::env::var("DISPLAY").is_ok() {
                        capture = CaptureSelection {
                            kind: CaptureBackendKind::X11Shm,
                            label: "X11 / XWayland Capture (Portal Timeout Fallback)".into(),
                            offset_x: capture_offset.0,
                            offset_y: capture_offset.1,
                        };
                    } else {
                        anyhow::bail!("ScreenCast Portal prompt timed out and no X11 DISPLAY is set");
                    }
                }
            }
        }

        let info_res = VideoSenderStartResult {
            encoder_label: encoder.display_label.clone(),
            capture_label: capture.label.clone(),
            hw_accelerated: encoder.hw_accelerated,
            actual_width: config.width,
            actual_height: config.height,
            actual_fps: config.fps,
        };

        let (stop_tx, mut stop_rx) = oneshot::channel();
        let codec = config.codec;
        let width = config.width;
        let height = config.height;
        let encoder_label = encoder.display_label.clone();
        let hw_accel = encoder.hw_accelerated;

        let mut gst_child: Option<tokio::process::Child> = None;

        let mut child = if capture.kind == CaptureBackendKind::PipeWirePortal {
            #[cfg(target_os = "linux")]
            {
                let sess = portal_session
                    .as_ref()
                    .context("missing portal session for PipeWire capture")?;
                let node_id = sess.node_id;
                let pw_fd = sess.raw_fd();

                // Stage 1: GStreamer pipewiresrc (using portal FD & node_id) -> raw NV12 frames on stdout
                let mut gst = Command::new("gst-launch-1.0");
                gst.args([
                    "-q",
                    "pipewiresrc",
                    &format!("fd={pw_fd}"),
                    &format!("path={node_id}"),
                    "do-timestamp=true",
                    "keepalive-time=1000",
                    "!",
                    "videoconvert",
                    "!",
                    "videoscale",
                    "!",
                    &format!(
                        "video/x-raw,format=NV12,width={},height={}",
                        config.width, config.height
                    ),
                    "!",
                    "fdsink",
                    "fd=1",
                ]);
                gst.stdout(Stdio::piped()).stderr(Stdio::piped());
                let mut gst_proc = gst
                    .spawn()
                    .context("failed to spawn gst-launch-1.0 pipewiresrc")?;
                if let Some(gst_err) = gst_proc.stderr.take() {
                    spawn_stderr_logger("gst-pipewire", gst_err);
                }
                let mut gst_out = gst_proc.stdout.take().context("gst stdout missing")?;

                // Stage 2: FFmpeg hardware VA-API (or software libx264) encoder reading raw NV12 from stdin
                let mut ff = Command::new("ffmpeg");
                ff.args(["-hide_banner", "-loglevel", "warning"]);
                if let Some(ref node) = encoder.vaapi_node {
                    if encoder.ffmpeg_encoder.ends_with("_vaapi") {
                        ff.args(["-vaapi_device", node]);
                    }
                }
                ff.args([
                    "-f",
                    "rawvideo",
                    "-pix_fmt",
                    "nv12",
                    "-s",
                    &format!("{}x{}", config.width, config.height),
                    "-r",
                    &config.fps.to_string(),
                    "-i",
                    "pipe:0",
                ]);
                ff.args(encoder.ffmpeg_encode_args(&config));
                ff.stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped());

                let mut ff_proc = ff
                    .spawn()
                    .with_context(|| format!("failed to spawn video encoder ({})", encoder.display_label))?;
                let mut ff_in = ff_proc.stdin.take().context("ffmpeg stdin missing")?;

                // Async bridge: GStreamer raw NV12 stdout -> FFmpeg stdin
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 256 * 1024];
                    loop {
                        match gst_out.read(&mut buf).await {
                            Ok(0) | Err(_) => break,
                            Ok(n) => {
                                if ff_in.write_all(&buf[..n]).await.is_err() {
                                    break;
                                }
                            }
                        }
                    }
                });

                gst_child = Some(gst_proc);
                ff_proc
            }
            #[cfg(not(target_os = "linux"))]
            {
                anyhow::bail!("PipeWirePortal is Linux-only")
            }
        } else {
            let mut f = Command::new("ffmpeg");
            f.args(["-hide_banner", "-loglevel", "warning"]);
            if let Some(ref node) = encoder.vaapi_node {
                if encoder.ffmpeg_encoder.ends_with("_vaapi") {
                    f.args(["-vaapi_device", node]);
                }
            }
            f.args(capture.ffmpeg_input_args(&config));
            f.args(encoder.ffmpeg_encode_args(&config));
            f.stdout(Stdio::piped()).stderr(Stdio::piped());
            f.spawn()
                .with_context(|| format!("failed to spawn video encoder ({})", encoder.display_label))?
        };

        if let Some(ff_err) = child.stderr.take() {
            spawn_stderr_logger("ffmpeg-sender", ff_err);
        }

        let mut stdout = child
            .stdout
            .take()
            .context("video encoder stdout unavailable")?;

        info!(
            "Video sender started: {} via {} ({}x{}@{}fps) -> {}",
            info_res.encoder_label,
            info_res.capture_label,
            config.width,
            config.height,
            config.fps,
            target
        );

        tokio::spawn(async move {
            // Keep portal_session alive for the entire streaming task lifetime
            let _keep_portal_alive = portal_session;
            let mut splitter = AnnexBFrameSplitter::new(codec);
            let mut read_buf = vec![0u8; 64 * 1024];
            let mut frame_id = 1u32;
            let mut window_start = Instant::now();
            let mut window_frames = 0u32;
            let mut window_bytes = 0usize;
            let mut total_frames = 0u64;

            loop {
                tokio::select! {
                    _ = &mut stop_rx => {
                        let _ = child.kill().await;
                        if let Some(mut g) = gst_child.take() {
                            let _ = g.kill().await;
                        }
                        break;
                    }
                    res = stdout.read(&mut read_buf) => {
                        match res {
                            Ok(0) => {
                                warn!("Video sender encoder stdout ended (total_frames={total_frames})");
                                let _ = child.kill().await;
                                if let Some(mut g) = gst_child.take() {
                                    let _ = g.kill().await;
                                }
                                break;
                            }
                            Ok(n) => {
                                let aus = splitter.push_bytes(&read_buf[..n]);
                                for au in aus {
                                    let flags = if au.is_keyframe { FLAG_KEYFRAME } else { 0 };
                                    let ts = now_unix_us();
                                    match transport
                                        .send_frame(target, MediaPacketKind::Video, frame_id, ts, flags, &au.data)
                                        .await
                                    {
                                        Ok(sent) => {
                                            window_bytes += sent;
                                            window_frames += 1;
                                            total_frames += 1;
                                        }
                                        Err(e) => {
                                            warn!("UDP video send error: {e}");
                                        }
                                    }
                                    frame_id = frame_id.wrapping_add(1);
                                }

                                let elapsed = window_start.elapsed().as_secs_f32();
                                if elapsed >= 0.5 {
                                    let fps = window_frames as f32 / elapsed;
                                    let mbps = (window_bytes as f32 * 8.0) / (elapsed * 1_000_000.0);
                                    if let Ok(mut st) = stats_out.write() {
                                        st.fps = fps;
                                        st.bitrate_mbps = mbps;
                                        st.width = width;
                                        st.height = height;
                                        st.codec_label = encoder_label.clone();
                                        st.hw_accelerated = hw_accel;
                                        st.frames_decoded = total_frames;
                                    }
                                    window_start = Instant::now();
                                    window_frames = 0;
                                    window_bytes = 0;
                                }
                            }
                            Err(e) => {
                                warn!("Video sender read error: {e}");
                                let _ = child.kill().await;
                                if let Some(mut g) = gst_child.take() {
                                    let _ = g.kill().await;
                                }
                                break;
                            }
                        }
                    }
                }
            }
        });

        Ok(Self {
            info: info_res,
            stop_tx: Some(stop_tx),
        })
    }

    pub fn stop(&mut self) {
        if let Some(tx) = self.stop_tx.take() {
            let _ = tx.send(());
        }
    }
}

fn spawn_stderr_logger(tag: &'static str, stderr: tokio::process::ChildStderr) {
    tokio::spawn(async move {
        let mut reader = BufReader::new(stderr).lines();
        while let Ok(Some(line)) = reader.next_line().await {
            let trimmed = line.trim();
            if !trimmed.is_empty() {
                warn!("[{tag}] {trimmed}");
            }
        }
    });
}

impl Drop for VideoSenderHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

fn spawn_decoder_child(
    width: u32,
    height: u32,
    codec: VideoCodec,
    hwaccel: Option<&str>,
    vaapi_node: Option<&str>,
) -> Result<tokio::process::Child> {
    let mut cmd = Command::new("ffmpeg");
    cmd.args([
        "-hide_banner",
        "-loglevel",
        "warning",
        "-err_detect",
        "ignore_err",
        "-probesize",
        "32768",
        "-analyzeduration",
        "100000",
        "-flags",
        "low_delay",
    ]);
    if let Some(hw) = hwaccel {
        cmd.args(["-hwaccel", hw]);
        if hw == "vaapi" {
            if let Some(node) = vaapi_node {
                cmd.args(["-hwaccel_device", node]);
            }
        }
    } else {
        cmd.args(["-threads", "4"]);
    }
    let in_fmt = match codec {
        VideoCodec::H264 => "h264",
        VideoCodec::Hevc => "hevc",
    };
    let scale_arg = format!("scale={width}:{height}:flags=lanczos");
    cmd.args([
        "-f",
        in_fmt,
        "-i",
        "pipe:0",
        "-fps_mode",
        "passthrough",
        "-vf",
        scale_arg.as_str(),
        "-f",
        "rawvideo",
        "-pix_fmt",
        "rgba",
        "-flush_packets",
        "1",
        "pipe:1",
    ]);
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    cmd.spawn().context("failed to spawn video decoder")
}

pub struct VideoReceiverHandle {
    pub local_port: u16,
    pub decoder_label: String,
    pub hw_accelerated: bool,
    stop_tx: Option<oneshot::Sender<()>>,
}

impl VideoReceiverHandle {
    #[allow(clippy::too_many_arguments)]
    pub async fn start(
        bind_port: u16,
        width: u32,
        height: u32,
        codec: VideoCodec,
        diag: &DiagnosticReport,
        frame_slot: LatestFrameSlot,
        stats_out: Arc<RwLock<StreamStats>>,
        audio_state: AudioControlState,
    ) -> Result<Self> {
        let transport = UdpMediaTransport::bind(&format!("0.0.0.0:{bind_port}")).await?;
        let local_port = transport.local_addr()?.port();
        let initial_decoder = select_decoder(codec, diag);

        let (stop_tx, mut stop_rx) = oneshot::channel();
        let decoder_label = initial_decoder.display_label.clone();
        let hw_accel = initial_decoder.hw_accelerated;

        let transport_arc = Arc::new(transport);
        let transport_stats = Arc::clone(&transport_arc);

        // Bounded queue decouples UDP receive from decoder restarts without buffering stale frames
        let (frame_tx, mut frame_rx) =
            tokio::sync::mpsc::channel::<deckcast_protocol::ReassembledFrame>(8);

        let udp_task = tokio::spawn(async move {
            loop {
                match transport_arc.recv_frame().await {
                    Ok(frame) => {
                        if frame_tx.try_send(frame).is_err() {
                            // Drop oldest pressure cleanly rather than blocking UDP socket reads
                            debug!("Video decoder queue busy; dropping stale frame");
                        }
                    }
                    Err(e) => {
                        warn!("UDP video recv error: {e}");
                        break;
                    }
                }
            }
        });

        let frame_bytes = (width as usize) * (height as usize) * 4;
        let vaapi_node = initial_decoder.vaapi_node.clone();
        let initial_hwaccel = initial_decoder.hwaccel.clone();

        // Self-healing Decoder Supervisor:
        // If HW VA-API decoder crashes on a dropped Wi-Fi UDP packet (VA_STATUS_ERROR_DECODING_ERROR),
        // immediately respawns in resilient Software mode and syncs on the next keyframe (<= 0.5s).
        tokio::spawn(async move {
            let mut use_hwaccel = initial_hwaccel;
            let mut current_label = if use_hwaccel.is_some() {
                initial_decoder.display_label.clone()
            } else {
                format!("{} Software", codec.display_name())
            };
            let mut is_hw = use_hwaccel.is_some();
            let mut total_decoded = 0u64;
            let mut wait_for_keyframe = false;

            loop {
                let Ok(mut child) = spawn_decoder_child(
                    width,
                    height,
                    codec,
                    use_hwaccel.as_deref(),
                    vaapi_node.as_deref(),
                ) else {
                    warn!("Failed to spawn decoder; stopping receiver supervisor");
                    break;
                };
                if let Some(dec_err) = child.stderr.take() {
                    spawn_stderr_logger("ffmpeg-decoder", dec_err);
                }
                let Some(mut dec_stdin) = child.stdin.take() else {
                    let _ = child.kill().await;
                    break;
                };
                let Some(mut dec_stdout) = child.stdout.take() else {
                    let _ = child.kill().await;
                    break;
                };

                let last_meta: Arc<RwLock<(u32, u64)>> = Arc::new(RwLock::new((0, 0)));
                let last_meta_rx = Arc::clone(&last_meta);
                let bytes_counter = Arc::new(std::sync::atomic::AtomicU64::new(0));
                let bytes_counter_rx = Arc::clone(&bytes_counter);

                let slot_clone = frame_slot.clone();
                let stats_reader = Arc::clone(&stats_out);
                let transport_for_stats = Arc::clone(&transport_stats);
                let audio_clone = audio_state.clone();
                let active_label = current_label.clone();
                let active_hw = is_hw;

                let (dead_tx, mut dead_rx) = oneshot::channel::<()>();

                let reader_task = tokio::spawn(async move {
                    let mut raw = vec![0u8; frame_bytes];
                    let mut win_start = Instant::now();
                    let mut win_frames = 0u32;
                    let mut local_decoded = total_decoded;

                    loop {
                        match dec_stdout.read_exact(&mut raw).await {
                            Ok(_) => {
                                let now_us = now_unix_us();
                                let (fid, cap_us) = last_meta_rx
                                    .read()
                                    .map(|g| *g)
                                    .unwrap_or((0, now_us));

                                slot_clone.publish(DecodedVideoFrame {
                                    width,
                                    height,
                                    rgba: raw.clone(),
                                    frame_id: fid,
                                    captured_at_us: cap_us,
                                    decoded_at_us: now_us,
                                });

                                win_frames += 1;
                                local_decoded += 1;

                                let elapsed = win_start.elapsed().as_secs_f32();
                                if elapsed >= 0.4 {
                                    let fps = win_frames as f32 / elapsed;
                                    let bytes = bytes_counter_rx
                                        .swap(0, std::sync::atomic::Ordering::Relaxed);
                                    let mbps = (bytes as f32 * 8.0) / (elapsed * 1_000_000.0);
                                    let e2e_ms = if now_us >= cap_us && (now_us - cap_us) < 2_000_000 {
                                        (now_us - cap_us) as f32 / 1000.0
                                    } else {
                                        let rtt = stats_reader
                                            .read()
                                            .map(|s| s.rtt_ms)
                                            .unwrap_or(4.0);
                                        (rtt * 0.5) + (1000.0 / fps.max(15.0)) * 0.6
                                    };
                                    let dropped = transport_for_stats.dropped_frames().await;
                                    let loss_pct = if local_decoded + dropped > 0 {
                                        (dropped as f32 / (local_decoded + dropped) as f32) * 100.0
                                    } else {
                                        0.0
                                    };

                                    if let Ok(mut st) = stats_reader.write() {
                                        st.fps = fps;
                                        st.e2e_latency_ms = e2e_ms;
                                        st.bitrate_mbps = mbps;
                                        st.width = width;
                                        st.height = height;
                                        st.codec_label = active_label.clone();
                                        st.hw_accelerated = active_hw;
                                        st.packet_loss_pct = loss_pct;
                                        st.frames_decoded = local_decoded;
                                        st.frames_dropped = dropped;
                                        st.audio_active = audio_clone.is_active();
                                    }
                                    win_start = Instant::now();
                                    win_frames = 0;
                                }
                            }
                            Err(_) => {
                                break;
                            }
                        }
                    }
                    let _ = dead_tx.send(());
                    local_decoded
                });

                let mut should_stop = false;
                loop {
                    tokio::select! {
                        _ = &mut stop_rx => {
                            should_stop = true;
                            break;
                        }
                        _ = &mut dead_rx => {
                            warn!("Video decoder process exited unexpectedly (was: {current_label})");
                            break;
                        }
                        maybe_frame = frame_rx.recv() => {
                            let Some(frame) = maybe_frame else {
                                should_stop = true;
                                break;
                            };
                            if wait_for_keyframe {
                                if (frame.flags & FLAG_KEYFRAME) == 0 {
                                    continue;
                                }
                                wait_for_keyframe = false;
                            }
                            bytes_counter.fetch_add(
                                frame.data.len() as u64,
                                std::sync::atomic::Ordering::Relaxed,
                            );
                            if let Ok(mut meta) = last_meta.write() {
                                *meta = (frame.frame_id, frame.timestamp_us);
                            }
                            if dec_stdin.write_all(&frame.data).await.is_err() {
                                warn!("Video decoder stdin broke (was: {current_label})");
                                break;
                            }
                        }
                    }
                }

                let _ = child.kill().await;
                if let Ok(updated_total) = reader_task.await {
                    total_decoded = updated_total;
                }

                if should_stop {
                    break;
                }

                // Auto-recover: switch from fragile HW decode to resilient Software decode and wait for next IDR
                if use_hwaccel.is_some() {
                    warn!(
                        "Switching Receiver from HW decode ({current_label}) to resilient Software decode after UDP frame error"
                    );
                    use_hwaccel = None;
                    is_hw = false;
                    current_label = format!("{} Software (Auto-Recovered)", codec.display_name());
                } else {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
                wait_for_keyframe = true;
            }

            udp_task.abort();
        });

        info!(
            "Video receiver listening on UDP :{} using {} ({}x{})",
            local_port, decoder_label, width, height
        );

        Ok(Self {
            local_port,
            decoder_label,
            hw_accelerated: hw_accel,
            stop_tx: Some(stop_tx),
        })
    }

    pub fn stop(&mut self) {
        if let Some(tx) = self.stop_tx.take() {
            let _ = tx.send(());
        }
    }
}

impl Drop for VideoReceiverHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diagnostics::run_system_diagnostics;
    use std::time::Duration;

    #[tokio::test]
    async fn loopback_video_pipeline_streams_and_decodes_frames() {
        let diag = run_system_diagnostics();
        if !diag.ffmpeg_available {
            return;
        }
        let slot = LatestFrameSlot::new();
        let rx_stats = Arc::new(RwLock::new(StreamStats::default()));
        let tx_stats = Arc::new(RwLock::new(StreamStats::default()));
        let audio = AudioControlState::default();

        let mut rx = VideoReceiverHandle::start(
            0,
            320,
            180,
            VideoCodec::H264,
            &diag,
            slot.clone(),
            rx_stats.clone(),
            audio,
        )
        .await
        .expect("receiver starts");

        let cfg = StreamConfig {
            width: 320,
            height: 180,
            fps: 30,
            bitrate_kbps: 2000,
            gop_frames: 15,
            codec: VideoCodec::H264,
            use_test_pattern: true,
            ..StreamConfig::default()
        };

        let target: SocketAddr = format!("127.0.0.1:{}", rx.local_port).parse().unwrap();
        let mut tx = VideoSenderHandle::start(target, cfg, &diag, (0, 0), tx_stats)
            .await
            .expect("sender starts");

        // Wait up to 4 seconds for decoded RGBA frames to arrive in LatestFrameSlot
        let deadline = Instant::now() + Duration::from_secs(4);
        let mut last_gen = 0u64;
        let mut decoded_count = 0u32;
        while Instant::now() < deadline && decoded_count < 3 {
            if let Some(frame) = slot.take_if_newer(&mut last_gen) {
                assert_eq!(frame.width, 320);
                assert_eq!(frame.height, 180);
                assert_eq!(frame.rgba.len(), 320 * 180 * 4);
                decoded_count += 1;
            } else {
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        }

        tx.stop();
        rx.stop();
        assert!(
            decoded_count >= 3,
            "expected >=3 decoded frames over loopback UDP, got {decoded_count}"
        );
    }
}
