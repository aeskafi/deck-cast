use anyhow::Result;
use deckcast_protocol::{MediaPacketKind, ReassembledFrame, StreamConfig};
use std::future::Future;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// Abstraction for platform screen capture sources (PipeWire Portal, X11, DXGI, ScreenCaptureKit, Synthetic).
pub trait CaptureBackend: Send + Sync {
    fn name(&self) -> &'static str;
    fn is_available(&self) -> bool;
    fn ffmpeg_input_args(&self, config: &StreamConfig) -> Vec<String>;
}

/// Abstraction for hardware/software video codecs (VA-API, NVENC, VideoToolbox, D3D11VA, libx264/x265, future AV1).
pub trait CodecBackend: Send + Sync {
    fn name(&self) -> &str;
    fn is_hardware(&self) -> bool;
    fn ffmpeg_encode_args(&self, config: &StreamConfig) -> Vec<String>;
}

/// Abstraction for media transport layer (default: low-latency UDP fragmented RTP-like transport; extensible to QUIC/WebRTC).
pub trait MediaTransport: Send + Sync {
    fn send_frame<'a>(
        &'a self,
        target: SocketAddr,
        kind: MediaPacketKind,
        frame_id: u32,
        timestamp_us: u64,
        flags: u8,
        payload: &'a [u8],
    ) -> Pin<Box<dyn Future<Output = Result<usize>> + Send + 'a>>;

    fn recv_frame<'a>(
        &'a self,
    ) -> Pin<Box<dyn Future<Output = Result<ReassembledFrame>> + Send + 'a>>;
}

#[derive(Debug, Clone)]
pub struct DecodedVideoFrame {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub frame_id: u32,
    pub captured_at_us: u64,
    pub decoded_at_us: u64,
}

/// Single-slot latest-frame handoff from the decoder thread to the GPU renderer.
/// Dropping older unrendered frames guarantees zero display queue latency buildup.
#[derive(Clone, Default)]
pub struct LatestFrameSlot {
    inner: Arc<Mutex<Option<DecodedVideoFrame>>>,
    generation: Arc<AtomicU64>,
}

impl LatestFrameSlot {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn publish(&self, frame: DecodedVideoFrame) {
        if let Ok(mut guard) = self.inner.lock() {
            *guard = Some(frame);
            self.generation.fetch_add(1, Ordering::Release);
        }
    }

    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }

    pub fn take_if_newer(&self, last_seen_gen: &mut u64) -> Option<DecodedVideoFrame> {
        let current = self.generation.load(Ordering::Acquire);
        if current == *last_seen_gen {
            return None;
        }
        let frame = self.inner.lock().ok().and_then(|mut g| g.take());
        if frame.is_some() {
            *last_seen_gen = current;
        }
        frame
    }

    pub fn clear(&self) {
        if let Ok(mut guard) = self.inner.lock() {
            *guard = None;
            self.generation.fetch_add(1, Ordering::Release);
        }
    }
}
