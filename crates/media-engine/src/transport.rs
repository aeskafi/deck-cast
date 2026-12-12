use crate::traits::MediaTransport;
use anyhow::{Context, Result};
use deckcast_protocol::{fragment_frame, FrameReassembler, MediaPacketKind, ReassembledFrame};
use socket2::{Domain, Protocol, Socket, Type};
use std::future::Future;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::Arc;
use tokio::net::UdpSocket;
use tokio::sync::Mutex;

pub struct UdpMediaTransport {
    socket: Arc<UdpSocket>,
    reassembler: Arc<Mutex<FrameReassembler>>,
}

impl UdpMediaTransport {
    pub async fn bind(addr: &str) -> Result<Self> {
        let sock_addr: SocketAddr = addr
            .parse()
            .with_context(|| format!("invalid UDP bind address: {addr}"))?;
        let domain = if sock_addr.is_ipv4() {
            Domain::IPV4
        } else {
            Domain::IPV6
        };
        let raw = Socket::new(domain, Type::DGRAM, Some(Protocol::UDP))
            .context("failed to create UDP socket")?;
        let _ = raw.set_reuse_address(true);
        // Large kernel socket buffers prevent packet drops during Wi-Fi keyframe bursts
        let _ = raw.set_recv_buffer_size(4 * 1024 * 1024);
        let _ = raw.set_send_buffer_size(2 * 1024 * 1024);
        raw.set_nonblocking(true)?;
        raw.bind(&sock_addr.into())
            .with_context(|| format!("failed to bind UDP media socket on {addr}"))?;

        let std_sock: std::net::UdpSocket = raw.into();
        let socket = UdpSocket::from_std(std_sock)?;
        Ok(Self {
            socket: Arc::new(socket),
            reassembler: Arc::new(Mutex::new(FrameReassembler::new(12))),
        })
    }

    pub fn local_addr(&self) -> Result<SocketAddr> {
        Ok(self.socket.local_addr()?)
    }

    pub async fn dropped_frames(&self) -> u64 {
        self.reassembler.lock().await.dropped_frames
    }

    pub async fn received_packets(&self) -> u64 {
        self.reassembler.lock().await.received_packets
    }
}

impl MediaTransport for UdpMediaTransport {
    fn send_frame<'a>(
        &'a self,
        target: SocketAddr,
        kind: MediaPacketKind,
        frame_id: u32,
        timestamp_us: u64,
        flags: u8,
        payload: &'a [u8],
    ) -> Pin<Box<dyn Future<Output = Result<usize>> + Send + 'a>> {
        Box::pin(async move {
            let packets = fragment_frame(kind, frame_id, timestamp_us, flags, payload);
            let pace_burst = packets.len() > 10;
            let mut total_bytes = 0usize;
            for (idx, pkt) in packets.iter().enumerate() {
                total_bytes += self.socket.send_to(pkt, target).await?;
                // Gentle micro-pacing on large keyframes prevents Wi-Fi ring buffer drops
                if pace_burst && (idx + 1) % 8 == 0 {
                    tokio::time::sleep(std::time::Duration::from_micros(150)).await;
                }
            }
            Ok(total_bytes)
        })
    }

    fn recv_frame<'a>(
        &'a self,
    ) -> Pin<Box<dyn Future<Output = Result<ReassembledFrame>> + Send + 'a>> {
        Box::pin(async move {
            let mut buf = vec![0u8; 2048];
            loop {
                let (len, _) = self.socket.recv_from(&mut buf).await?;
                let mut reasm = self.reassembler.lock().await;
                if let Ok(Some(frame)) = reasm.push_packet(&buf[..len]) {
                    return Ok(frame);
                }
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use deckcast_protocol::FLAG_KEYFRAME;

    #[tokio::test]
    async fn udp_transport_roundtrip_multi_fragment_frame() {
        let rx = UdpMediaTransport::bind("127.0.0.1:0").await.unwrap();
        let tx = UdpMediaTransport::bind("127.0.0.1:0").await.unwrap();
        let rx_addr = rx.local_addr().unwrap();

        let payload: Vec<u8> = (0..8192).map(|i| (i % 199) as u8).collect();
        let payload_clone = payload.clone();

        let send_task = tokio::spawn(async move {
            tx.send_frame(
                rx_addr,
                MediaPacketKind::Video,
                10,
                123456,
                FLAG_KEYFRAME,
                &payload_clone,
            )
            .await
            .unwrap()
        });

        let frame = rx.recv_frame().await.unwrap();
        send_task.await.unwrap();
        assert_eq!(frame.frame_id, 10);
        assert_eq!(frame.data, payload);
    }
}
