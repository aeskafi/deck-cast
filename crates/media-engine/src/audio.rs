use crate::diagnostics::command_exists;
use anyhow::{Context, Result};
use std::net::SocketAddr;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::process::Command;
use tokio::sync::oneshot;
use tracing::{debug, info, warn};

/// 48 kHz, 2 channels, s16le, 20 ms decoded chunk = 960 samples * 4 bytes = 3840 bytes.
pub const AUDIO_SAMPLE_RATE: u32 = 48_000;
pub const AUDIO_CHANNELS: u16 = 2;
pub const AUDIO_CHUNK_BYTES: usize = 3840;

#[derive(Clone)]
pub struct AudioControlState {
    muted: Arc<AtomicBool>,
    /// Stored as f32 bits (`0.0..=1.5`).
    volume_bits: Arc<AtomicU32>,
    active: Arc<AtomicBool>,
}

impl Default for AudioControlState {
    fn default() -> Self {
        Self {
            muted: Arc::new(AtomicBool::new(false)),
            volume_bits: Arc::new(AtomicU32::new(1.0f32.to_bits())),
            active: Arc::new(AtomicBool::new(false)),
        }
    }
}

impl AudioControlState {
    pub fn set_muted(&self, muted: bool) {
        self.muted.store(muted, Ordering::Relaxed);
    }

    pub fn is_muted(&self) -> bool {
        self.muted.load(Ordering::Relaxed)
    }

    pub fn set_volume(&self, volume: f32) {
        let clamped = volume.clamp(0.0, 1.5);
        self.volume_bits.store(clamped.to_bits(), Ordering::Relaxed);
    }

    pub fn volume(&self) -> f32 {
        f32::from_bits(self.volume_bits.load(Ordering::Relaxed))
    }

    pub fn is_active(&self) -> bool {
        self.active.load(Ordering::Relaxed)
    }

    fn set_active(&self, val: bool) {
        self.active.store(val, Ordering::Relaxed);
    }
}

/// Apply gain with smooth linear ramping from `prev_gain` to `target_gain` across the
/// stereo s16le buffer so muting, unmuting, or dragging the volume slider never clicks/pops.
pub fn apply_pcm_s16le_gain_ramped(samples: &mut [u8], prev_gain: &mut f32, muted: bool, volume: f32) {
    let target = if muted { 0.0 } else { volume.clamp(0.0, 1.5) };
    let start = *prev_gain;

    if start <= 0.0001 && target <= 0.0001 {
        samples.fill(0);
        *prev_gain = 0.0;
        return;
    }
    if (start - 1.0).abs() < 0.002 && (target - 1.0).abs() < 0.002 {
        *prev_gain = 1.0;
        return;
    }

    // Ramp across stereo frames (4 bytes per frame: L i16 + R i16)
    let frame_count = samples.len() / 4;
    if frame_count == 0 {
        *prev_gain = target;
        return;
    }
    let denom = frame_count as f32;
    for (idx, frame) in samples.chunks_exact_mut(4).enumerate() {
        let t = (idx + 1) as f32 / denom;
        let g = start + (target - start) * t;
        let l = i16::from_le_bytes([frame[0], frame[1]]);
        let r = i16::from_le_bytes([frame[2], frame[3]]);
        let l_out = ((l as f32) * g).clamp(i16::MIN as f32, i16::MAX as f32) as i16;
        let r_out = ((r as f32) * g).clamp(i16::MIN as f32, i16::MAX as f32) as i16;
        frame[0..2].copy_from_slice(&l_out.to_le_bytes());
        frame[2..4].copy_from_slice(&r_out.to_le_bytes());
    }
    *prev_gain = target;
}

/// Simple non-ramped gain helper kept for convenience/tests.
pub fn apply_pcm_s16le_gain(samples: &mut [u8], muted: bool, volume: f32) {
    let mut g = if muted { 0.0 } else { volume.clamp(0.0, 1.5) };
    apply_pcm_s16le_gain_ramped(samples, &mut g, muted, volume);
}

fn ffmpeg_supports_libopus() -> bool {
    std::process::Command::new("ffmpeg")
        .args(["-hide_banner", "-encoders"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).contains("libopus"))
        .unwrap_or(false)
}

/// Wire protocol byte sent at the start of the dedicated TCP_NODELAY audio stream:
/// `1` = Ogg-Opus (128 kbps, 20 ms lowdelay, 12x lower Wi-Fi bandwidth, zero jitter/loss),
/// `2` = Raw 48 kHz stereo s16le PCM fallback.
const AUDIO_WIRE_OGG_OPUS: u8 = 1;
const AUDIO_WIRE_RAW_PCM: u8 = 2;

pub struct AudioSenderHandle {
    stop_tx: Option<oneshot::Sender<()>>,
}

impl AudioSenderHandle {
    pub async fn start(target: SocketAddr, use_test_tone: bool) -> Result<Self> {
        let mut stream = tokio::time::timeout(
            std::time::Duration::from_secs(4),
            TcpStream::connect(target),
        )
        .await
        .context("audio TCP connect timed out")?
        .with_context(|| format!("failed to connect audio TCP stream to {target}"))?;
        let _ = stream.set_nodelay(true);

        let use_opus = ffmpeg_supports_libopus();
        let mode_byte = if use_opus {
            AUDIO_WIRE_OGG_OPUS
        } else {
            AUDIO_WIRE_RAW_PCM
        };
        stream.write_all(&[mode_byte]).await?;
        stream.flush().await?;

        let (stop_tx, mut stop_rx) = oneshot::channel();

        tokio::spawn(async move {
            let mut cmd = Command::new("ffmpeg");
            cmd.args(["-hide_banner", "-loglevel", "error", "-fflags", "nobuffer"]);
            if use_test_tone {
                cmd.args([
                    "-re",
                    "-f",
                    "lavfi",
                    "-i",
                    "sine=frequency=440:sample_rate=48000",
                ]);
            } else if cfg!(target_os = "linux") {
                let source = detect_linux_audio_monitor().unwrap_or_else(|| "default".into());
                cmd.args(["-thread_queue_size", "256", "-f", "pulse", "-i", &source]);
            } else if cfg!(target_os = "macos") {
                cmd.args(["-f", "avfoundation", "-i", ":0"]);
            } else {
                cmd.args(["-f", "dshow", "-i", "audio=virtual-audio-capturer"]);
            }

            // Smooth async resampling eliminates PipeWire/PulseAudio clock-slip crackles
            cmd.args([
                "-af",
                "aresample=async=1:first_pts=0",
                "-ac",
                "2",
                "-ar",
                "48000",
            ]);

            if use_opus {
                cmd.args([
                    "-c:a",
                    "libopus",
                    "-b:a",
                    "128k",
                    "-vbr",
                    "off",
                    "-frame_duration",
                    "20",
                    "-application",
                    "lowdelay",
                    "-f",
                    "ogg",
                    "-page_duration",
                    "20000",
                    "-flush_packets",
                    "1",
                    "pipe:1",
                ]);
            } else {
                cmd.args(["-f", "s16le", "-flush_packets", "1", "pipe:1"]);
            }

            cmd.stdout(Stdio::piped()).stderr(Stdio::null());

            let Ok(mut child) = cmd.spawn() else {
                warn!("Audio sender: failed to spawn ffmpeg audio capture");
                return;
            };
            let Some(mut stdout) = child.stdout.take() else {
                let _ = child.kill().await;
                return;
            };

            info!(
                "Audio sender streaming {} over TCP_NODELAY to {target}",
                if use_opus {
                    "48kHz stereo Opus 128kbps (lowdelay)"
                } else {
                    "48kHz stereo PCM"
                }
            );

            let mut buf = vec![0u8; 4096];
            loop {
                tokio::select! {
                    _ = &mut stop_rx => {
                        let _ = child.kill().await;
                        break;
                    }
                    read_res = stdout.read(&mut buf) => {
                        match read_res {
                            Ok(0) | Err(_) => {
                                debug!("Audio sender stream ended");
                                let _ = child.kill().await;
                                break;
                            }
                            Ok(n) => {
                                if stream.write_all(&buf[..n]).await.is_err() {
                                    let _ = child.kill().await;
                                    break;
                                }
                            }
                        }
                    }
                }
            }
        });

        Ok(Self {
            stop_tx: Some(stop_tx),
        })
    }

    pub fn stop(&mut self) {
        if let Some(tx) = self.stop_tx.take() {
            let _ = tx.send(());
        }
    }
}

impl Drop for AudioSenderHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

fn detect_linux_audio_monitor() -> Option<String> {
    let out = std::process::Command::new("pactl")
        .args(["get-default-sink"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let sink = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if sink.is_empty() {
        None
    } else {
        Some(format!("{sink}.monitor"))
    }
}

pub struct AudioReceiverHandle {
    pub local_port: u16,
    stop_tx: Option<oneshot::Sender<()>>,
}

impl AudioReceiverHandle {
    pub async fn start(bind_port: u16, control: AudioControlState, headless: bool) -> Result<Self> {
        let listener = TcpListener::bind(format!("0.0.0.0:{bind_port}"))
            .await
            .with_context(|| format!("failed to bind audio TCP port {bind_port}"))?;
        let local_port = listener.local_addr()?.port();
        let (stop_tx, mut stop_rx) = oneshot::channel();

        tokio::spawn(async move {
            let mut stream = tokio::select! {
                _ = &mut stop_rx => return,
                res = listener.accept() => {
                    match res {
                        Ok((s, peer)) => {
                            let _ = s.set_nodelay(true);
                            info!("Audio receiver connected from {peer} on TCP :{local_port}");
                            s
                        }
                        Err(e) => {
                            warn!("Audio accept error: {e}");
                            return;
                        }
                    }
                }
            };

            let mut mode_buf = [0u8; 1];
            if stream.read_exact(&mut mode_buf).await.is_err() {
                return;
            }
            let wire_mode = mode_buf[0];

            let mut player = if headless {
                None
            } else {
                spawn_audio_player()
            };
            let mut player_stdin = player.as_mut().and_then(|c| c.stdin.take());
            let mut prev_gain = if control.is_muted() {
                0.0
            } else {
                control.volume()
            };

            if wire_mode == AUDIO_WIRE_OGG_OPUS {
                // Spawn low-latency FFmpeg Ogg-Opus -> s16le PCM decoder
                let mut dec = Command::new("ffmpeg");
                dec.args([
                    "-hide_banner",
                    "-loglevel",
                    "error",
                    "-probesize",
                    "4096",
                    "-analyzeduration",
                    "50000",
                    "-f",
                    "ogg",
                    "-i",
                    "pipe:0",
                    "-f",
                    "s16le",
                    "-ac",
                    "2",
                    "-ar",
                    "48000",
                    "-flush_packets",
                    "1",
                    "pipe:1",
                ])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null());

                let Ok(mut dec_child) = dec.spawn() else {
                    warn!("Audio receiver failed to spawn ffmpeg Opus decoder");
                    if let Some(mut p) = player {
                        let _ = p.kill().await;
                    }
                    return;
                };
                let Some(mut dec_stdin) = dec_child.stdin.take() else {
                    let _ = dec_child.kill().await;
                    return;
                };
                let Some(mut dec_stdout) = dec_child.stdout.take() else {
                    let _ = dec_child.kill().await;
                    return;
                };

                // Feed TCP Ogg-Opus stream into decoder stdin
                let feed_task = tokio::spawn(async move {
                    let mut net_buf = vec![0u8; 4096];
                    loop {
                        match stream.read(&mut net_buf).await {
                            Ok(0) | Err(_) => break,
                            Ok(n) => {
                                if dec_stdin.write_all(&net_buf[..n]).await.is_err() {
                                    break;
                                }
                            }
                        }
                    }
                });

                // Hardware-clock-paced playback: read 20 ms decoded PCM chunks and pipe straight into PipeWire/PulseAudio
                let mut pcm = vec![0u8; AUDIO_CHUNK_BYTES];
                loop {
                    tokio::select! {
                        _ = &mut stop_rx => {
                            feed_task.abort();
                            let _ = dec_child.kill().await;
                            if let Some(mut p) = player {
                                let _ = p.kill().await;
                            }
                            control.set_active(false);
                            break;
                        }
                        res = dec_stdout.read_exact(&mut pcm) => {
                            match res {
                                Ok(_) => {
                                    control.set_active(true);
                                    apply_pcm_s16le_gain_ramped(
                                        &mut pcm,
                                        &mut prev_gain,
                                        control.is_muted(),
                                        control.volume(),
                                    );
                                    if let Some(ref mut writer) = player_stdin {
                                        if writer.write_all(&pcm).await.is_err() {
                                            player_stdin = None;
                                        }
                                    }
                                }
                                Err(_) => {
                                    feed_task.abort();
                                    let _ = dec_child.kill().await;
                                    if let Some(mut p) = player {
                                        let _ = p.kill().await;
                                    }
                                    control.set_active(false);
                                    break;
                                }
                            }
                        }
                    }
                }
            } else {
                // Raw s16le PCM fallback
                let mut pcm = vec![0u8; AUDIO_CHUNK_BYTES];
                loop {
                    tokio::select! {
                        _ = &mut stop_rx => {
                            if let Some(mut p) = player {
                                let _ = p.kill().await;
                            }
                            control.set_active(false);
                            break;
                        }
                        res = stream.read_exact(&mut pcm) => {
                            match res {
                                Ok(_) => {
                                    control.set_active(true);
                                    apply_pcm_s16le_gain_ramped(
                                        &mut pcm,
                                        &mut prev_gain,
                                        control.is_muted(),
                                        control.volume(),
                                    );
                                    if let Some(ref mut writer) = player_stdin {
                                        if writer.write_all(&pcm).await.is_err() {
                                            player_stdin = None;
                                        }
                                    }
                                }
                                Err(_) => {
                                    if let Some(mut p) = player {
                                        let _ = p.kill().await;
                                    }
                                    control.set_active(false);
                                    break;
                                }
                            }
                        }
                    }
                }
            }
        });

        Ok(Self {
            local_port,
            stop_tx: Some(stop_tx),
        })
    }

    pub fn stop(&mut self) {
        if let Some(tx) = self.stop_tx.take() {
            let _ = tx.send(());
        }
    }
}

impl Drop for AudioReceiverHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

fn spawn_audio_player() -> Option<tokio::process::Child> {
    if command_exists("pw-play") {
        let mut cmd = Command::new("pw-play");
        cmd.args([
            "--raw",
            "--format=s16",
            "--rate=48000",
            "--channels=2",
            "--latency=80ms",
            "-",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
        if let Ok(c) = cmd.spawn() {
            info!("Audio receiver using pw-play (PipeWire smooth 80ms clock-paced)");
            return Some(c);
        }
    }
    if command_exists("paplay") {
        let mut cmd = Command::new("paplay");
        cmd.args([
            "--raw",
            "--format=s16le",
            "--rate=48000",
            "--channels=2",
            "--latency-msec=80",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
        if let Ok(c) = cmd.spawn() {
            info!("Audio receiver using paplay (PulseAudio smooth 80ms clock-paced)");
            return Some(c);
        }
    }
    if command_exists("ffplay") {
        let mut cmd = Command::new("ffplay");
        cmd.args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-nodisp",
            "-autoexit",
            "-f",
            "s16le",
            "-ar",
            "48000",
            "-ch_layout",
            "stereo",
            "-i",
            "pipe:0",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
        if let Ok(c) = cmd.spawn() {
            info!("Audio receiver using ffplay");
            return Some(c);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn pcm_gain_ramping_and_mute_work_smoothly() {
        let mut pcm = Vec::new();
        for _ in 0..4 {
            pcm.extend_from_slice(&1000i16.to_le_bytes());
            pcm.extend_from_slice(&(-2000i16).to_le_bytes());
        }
        let mut prev = 0.0f32;
        apply_pcm_s16le_gain_ramped(&mut pcm, &mut prev, false, 1.0);
        // First sample should be 25% (smooth ramp up from 0 -> 1 over 4 frames), last sample 100%
        assert_eq!(i16::from_le_bytes([pcm[0], pcm[1]]), 250);
        assert_eq!(i16::from_le_bytes([pcm[12], pcm[13]]), 1000);
        assert!((prev - 1.0).abs() < 0.001);

        apply_pcm_s16le_gain(&mut pcm, true, 1.0);
        assert!(pcm.iter().all(|&b| b == 0));
    }

    #[tokio::test]
    async fn loopback_tcp_opus_audio_streams_cleanly() {
        if !command_exists("ffmpeg") {
            return;
        }
        let ctrl = AudioControlState::default();
        let mut rx = AudioReceiverHandle::start(0, ctrl.clone(), true)
            .await
            .expect("audio receiver starts");
        let target: SocketAddr = format!("127.0.0.1:{}", rx.local_port).parse().unwrap();
        let mut tx = AudioSenderHandle::start(target, true)
            .await
            .expect("audio sender starts");

        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline && !ctrl.is_active() {
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
        let active = ctrl.is_active();
        tx.stop();
        rx.stop();
        assert!(active, "expected Opus audio loopback to activate smoothly");
    }
}
