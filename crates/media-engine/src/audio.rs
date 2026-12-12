use crate::diagnostics::command_exists;
use crate::pipeline::now_unix_us;
use crate::traits::MediaTransport;
use crate::transport::UdpMediaTransport;
use anyhow::Result;
use deckcast_protocol::MediaPacketKind;
use std::collections::VecDeque;
use std::net::SocketAddr;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;
use tokio::sync::{oneshot, Mutex};
use tracing::{debug, info, warn};

/// 48 kHz, 2 channels, s16le, 5 ms frame = 240 samples * 4 bytes = 960 bytes.
/// Fits inside a single unfragmented UDP packet (960 + 24 = 984 B < 1500 B MTU),
/// eliminating multi-fragment Wi-Fi packet loss on audio.
pub const AUDIO_SAMPLE_RATE: u32 = 48_000;
pub const AUDIO_CHANNELS: u16 = 2;
pub const AUDIO_CHUNK_BYTES: usize = 960;
pub const AUDIO_CHUNK_MS: u64 = 5;

/// Pre-buffer 10 packets (~50 ms) to absorb Wi-Fi jitter cleanly, and cap at 32 packets (~160 ms)
/// so audio stays tightly synchronized with video.
const JITTER_PREBUFFER_CHUNKS: usize = 10;
const JITTER_MAX_CHUNKS: usize = 32;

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

/// Adaptive jitter buffer that smooths Wi-Fi UDP arrival bursts into a steady PCM stream.
pub struct AudioJitterBuffer {
    queue: VecDeque<Vec<u8>>,
    primed: bool,
    prebuffer: usize,
    max_chunks: usize,
}

impl AudioJitterBuffer {
    pub fn new(prebuffer: usize, max_chunks: usize) -> Self {
        Self {
            queue: VecDeque::with_capacity(max_chunks),
            primed: false,
            prebuffer: prebuffer.max(1),
            max_chunks: max_chunks.max(prebuffer + 2),
        }
    }

    pub fn push(&mut self, chunk: Vec<u8>) {
        while self.queue.len() >= self.max_chunks {
            self.queue.pop_front();
        }
        self.queue.push_back(chunk);
        if !self.primed && self.queue.len() >= self.prebuffer {
            self.primed = true;
        }
    }

    /// Pop the next paced chunk, returning `None` while initially priming.
    /// On momentary underrun after priming, fades cleanly to silence instead of stalling playback.
    pub fn pop_paced(&mut self) -> Option<Vec<u8>> {
        if !self.primed {
            return None;
        }
        match self.queue.pop_front() {
            Some(c) => Some(c),
            None => {
                // Re-prime cleanly on extended dropout
                self.primed = false;
                Some(vec![0u8; AUDIO_CHUNK_BYTES])
            }
        }
    }

    pub fn len(&self) -> usize {
        self.queue.len()
    }

    pub fn is_empty(&self) -> bool {
        self.queue.is_empty()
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
                cmd.args(["-thread_queue_size", "128", "-f", "pulse", "-i", &source]);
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

            info!("Audio sender streaming 48kHz stereo PCM (5ms unfragmented UDP) to {target}");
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

        let jitter = Arc::new(Mutex::new(AudioJitterBuffer::new(
            JITTER_PREBUFFER_CHUNKS,
            JITTER_MAX_CHUNKS,
        )));
        let jitter_rx = Arc::clone(&jitter);
        let control_rx = control.clone();

        // Task 1: Receive UDP audio datagrams into adaptive jitter buffer
        let rx_task = tokio::spawn(async move {
            loop {
                match transport.recv_frame().await {
                    Ok(frame) => {
                        control_rx.set_active(true);
                        let mut jb = jitter_rx.lock().await;
                        jb.push(frame.data);
                    }
                    Err(e) => {
                        warn!("Audio UDP recv error: {e}");
                        break;
                    }
                }
            }
        });

        // Task 2: Steady 5ms paced playback into PipeWire/PulseAudio (smooth Wi-Fi jitter absorption)
        tokio::spawn(async move {
            let mut player = if headless {
                None
            } else {
                spawn_audio_player()
            };
            let mut stdin = player.as_mut().and_then(|c| c.stdin.take());
            let mut ticker = tokio::time::interval(Duration::from_millis(AUDIO_CHUNK_MS));
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

            loop {
                tokio::select! {
                    _ = &mut stop_rx => {
                        rx_task.abort();
                        if let Some(mut c) = player {
                            let _ = c.kill().await;
                        }
                        control.set_active(false);
                        break;
                    }
                    _ = ticker.tick() => {
                        let maybe_chunk = {
                            let mut jb = jitter.lock().await;
                            jb.pop_paced()
                        };
                        if let Some(mut pcm) = maybe_chunk {
                            apply_pcm_s16le_gain(&mut pcm, control.is_muted(), control.volume());
                            if let Some(ref mut writer) = stdin {
                                if writer.write_all(&pcm).await.is_err() {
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
            "--latency=60ms",
            "-",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
        if let Ok(c) = cmd.spawn() {
            info!("Audio receiver using pw-play (PipeWire jitter-buffered 60ms)");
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
            "--latency-msec=60",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
        if let Ok(c) = cmd.spawn() {
            info!("Audio receiver using paplay (PulseAudio jitter-buffered 60ms)");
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

    #[test]
    fn jitter_buffer_primes_paces_and_caps_latency() {
        let mut jb = AudioJitterBuffer::new(3, 6);
        jb.push(vec![1; AUDIO_CHUNK_BYTES]);
        assert!(jb.pop_paced().is_none(), "should wait until prebuffered");
        jb.push(vec![2; AUDIO_CHUNK_BYTES]);
        jb.push(vec![3; AUDIO_CHUNK_BYTES]);
        assert_eq!(jb.pop_paced().unwrap()[0], 1);

        // Overflowing caps queue cleanly
        for i in 10..20u8 {
            jb.push(vec![i; AUDIO_CHUNK_BYTES]);
        }
        assert!(jb.len() <= 6);
    }
}
