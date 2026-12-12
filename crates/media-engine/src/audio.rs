use crate::diagnostics::command_exists;
use crate::pipeline::now_unix_us;
use crate::traits::MediaTransport;
use crate::transport::UdpMediaTransport;
use anyhow::Result;
use deckcast_protocol::MediaPacketKind;
use std::net::SocketAddr;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;
use tokio::sync::oneshot;
use tracing::{debug, info, warn};

/// 48 kHz, 2 channels, s16le, 10 ms frame = 480 samples * 4 bytes = 1920 bytes.
pub const AUDIO_SAMPLE_RATE: u32 = 48_000;
pub const AUDIO_CHANNELS: u16 = 2;
pub const AUDIO_CHUNK_BYTES: usize = 1920;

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

pub fn apply_pcm_s16le_gain(samples: &mut [u8], muted: bool, volume: f32) {
    if muted || volume <= 0.0001 {
        samples.fill(0);
        return;
    }
    if (volume - 1.0).abs() < 0.005 {
        return;
    }
    for chunk in samples.chunks_exact_mut(2) {
        let s = i16::from_le_bytes([chunk[0], chunk[1]]);
        let scaled = ((s as f32) * volume).clamp(i16::MIN as f32, i16::MAX as f32) as i16;
        chunk.copy_from_slice(&scaled.to_le_bytes());
    }
}

pub struct AudioSenderHandle {
    stop_tx: Option<oneshot::Sender<()>>,
}

impl AudioSenderHandle {
    pub async fn start(target: SocketAddr, use_test_tone: bool) -> Result<Self> {
        let transport = UdpMediaTransport::bind("0.0.0.0:0").await?;
        let (stop_tx, mut stop_rx) = oneshot::channel();

        tokio::spawn(async move {
            let mut cmd = Command::new("ffmpeg");
            cmd.args(["-hide_banner", "-loglevel", "error"]);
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
                cmd.args(["-f", "pulse", "-i", &source]);
            } else if cfg!(target_os = "macos") {
                cmd.args(["-f", "avfoundation", "-i", ":0"]);
            } else {
                cmd.args(["-f", "dshow", "-i", "audio=virtual-audio-capturer"]);
            }

            cmd.args([
                "-ac",
                "2",
                "-ar",
                "48000",
                "-f",
                "s16le",
                "-flush_packets",
                "1",
                "pipe:1",
            ]);
            cmd.stdout(Stdio::piped()).stderr(Stdio::null());

            let Ok(mut child) = cmd.spawn() else {
                warn!("Audio sender: failed to spawn ffmpeg audio capture");
                return;
            };
            let Some(mut stdout) = child.stdout.take() else {
                let _ = child.kill().await;
                return;
            };

            info!("Audio sender streaming 48kHz stereo PCM to {target}");
            let mut frame_id = 1u32;
            let mut buf = vec![0u8; AUDIO_CHUNK_BYTES];

            loop {
                tokio::select! {
                    _ = &mut stop_rx => {
                        let _ = child.kill().await;
                        break;
                    }
                    read_res = stdout.read_exact(&mut buf) => {
                        match read_res {
                            Ok(_) => {
                                let ts = now_unix_us();
                                let _ = transport
                                    .send_frame(target, MediaPacketKind::Audio, frame_id, ts, 0, &buf)
                                    .await;
                                frame_id = frame_id.wrapping_add(1);
                            }
                            Err(_) => {
                                debug!("Audio sender stream ended");
                                let _ = child.kill().await;
                                break;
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
        let transport = UdpMediaTransport::bind(&format!("0.0.0.0:{bind_port}")).await?;
        let local_port = transport.local_addr()?.port();
        let (stop_tx, mut stop_rx) = oneshot::channel();

        tokio::spawn(async move {
            let mut player = if headless {
                None
            } else {
                spawn_audio_player()
            };
            let mut stdin = player.as_mut().and_then(|c| c.stdin.take());

            loop {
                tokio::select! {
                    _ = &mut stop_rx => {
                        if let Some(mut c) = player {
                            let _ = c.kill().await;
                        }
                        control.set_active(false);
                        break;
                    }
                    frame_res = transport.recv_frame() => {
                        if let Ok(mut frame) = frame_res {
                            control.set_active(true);
                            apply_pcm_s16le_gain(&mut frame.data, control.is_muted(), control.volume());
                            if let Some(ref mut writer) = stdin {
                                if writer.write_all(&frame.data).await.is_err() {
                                    stdin = None;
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
            "--latency=20ms",
            "-",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
        if let Ok(c) = cmd.spawn() {
            info!("Audio receiver using pw-play (PipeWire low-latency)");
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
            "--latency-msec=20",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
        if let Ok(c) = cmd.spawn() {
            info!("Audio receiver using paplay (PulseAudio low-latency)");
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

    #[test]
    fn pcm_gain_and_mute_work_correctly() {
        let mut pcm = Vec::new();
        pcm.extend_from_slice(&1000i16.to_le_bytes());
        pcm.extend_from_slice(&(-2000i16).to_le_bytes());
        apply_pcm_s16le_gain(&mut pcm, false, 0.5);
        assert_eq!(i16::from_le_bytes([pcm[0], pcm[1]]), 500);
        assert_eq!(i16::from_le_bytes([pcm[2], pcm[3]]), -1000);

        apply_pcm_s16le_gain(&mut pcm, true, 1.0);
        assert_eq!(pcm, vec![0, 0, 0, 0]);
    }
}
