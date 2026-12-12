use crate::messages::ProtocolError;
use std::collections::BTreeMap;

pub const MEDIA_MAGIC: [u8; 2] = *b"DC";
pub const MEDIA_HEADER_SIZE: usize = 24;
/// MTU-safe UDP payload size per fragment (fits cleanly in 1500B Ethernet/Wi-Fi/USB-C MTU).
pub const MAX_UDP_PAYLOAD: usize = 1200;

pub const FLAG_KEYFRAME: u8 = 0x01;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum MediaPacketKind {
    Video = 1,
    Audio = 2,
}

impl TryFrom<u8> for MediaPacketKind {
    type Error = ProtocolError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            1 => Ok(MediaPacketKind::Video),
            2 => Ok(MediaPacketKind::Audio),
            _ => Err(ProtocolError::InvalidHeader),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MediaPacketHeader {
    pub kind: MediaPacketKind,
    pub flags: u8,
    pub frame_id: u32,
    pub chunk_index: u16,
    pub chunk_count: u16,
    pub timestamp_us: u64,
    pub payload_len: u16,
}

impl MediaPacketHeader {
    pub fn encode(&self, buf: &mut [u8; MEDIA_HEADER_SIZE]) {
        buf[0..2].copy_from_slice(&MEDIA_MAGIC);
        buf[2] = self.kind as u8;
        buf[3] = self.flags;
        buf[4..8].copy_from_slice(&self.frame_id.to_be_bytes());
        buf[8..10].copy_from_slice(&self.chunk_index.to_be_bytes());
        buf[10..12].copy_from_slice(&self.chunk_count.to_be_bytes());
        buf[12..20].copy_from_slice(&self.timestamp_us.to_be_bytes());
        buf[20..22].copy_from_slice(&self.payload_len.to_be_bytes());
        buf[22..24].copy_from_slice(&0u16.to_be_bytes());
    }

    pub fn decode(buf: &[u8]) -> Result<Self, ProtocolError> {
        if buf.len() < MEDIA_HEADER_SIZE || buf[0..2] != MEDIA_MAGIC {
            return Err(ProtocolError::InvalidHeader);
        }
        let kind = MediaPacketKind::try_from(buf[2])?;
        let flags = buf[3];
        let frame_id = u32::from_be_bytes(buf[4..8].try_into().unwrap());
        let chunk_index = u16::from_be_bytes(buf[8..10].try_into().unwrap());
        let chunk_count = u16::from_be_bytes(buf[10..12].try_into().unwrap());
        let timestamp_us = u64::from_be_bytes(buf[12..20].try_into().unwrap());
        let payload_len = u16::from_be_bytes(buf[20..22].try_into().unwrap());

        if chunk_count == 0 || chunk_index >= chunk_count {
            return Err(ProtocolError::InvalidHeader);
        }
        if buf.len() < MEDIA_HEADER_SIZE + payload_len as usize {
            return Err(ProtocolError::InvalidHeader);
        }

        Ok(Self {
            kind,
            flags,
            frame_id,
            chunk_index,
            chunk_count,
            timestamp_us,
            payload_len,
        })
    }
}

/// Split a media frame (encoded H.264/HEVC access unit or PCM audio chunk) into MTU-safe UDP datagrams.
pub fn fragment_frame(
    kind: MediaPacketKind,
    frame_id: u32,
    timestamp_us: u64,
    flags: u8,
    data: &[u8],
) -> Vec<Vec<u8>> {
    if data.is_empty() {
        return Vec::new();
    }
    let chunk_count = data.len().div_ceil(MAX_UDP_PAYLOAD);
    debug_assert!(chunk_count <= u16::MAX as usize);
    let chunk_count_u16 = chunk_count as u16;

    let mut packets = Vec::with_capacity(chunk_count);
    for (idx, chunk) in data.chunks(MAX_UDP_PAYLOAD).enumerate() {
        let header = MediaPacketHeader {
            kind,
            flags,
            frame_id,
            chunk_index: idx as u16,
            chunk_count: chunk_count_u16,
            timestamp_us,
            payload_len: chunk.len() as u16,
        };
        let mut hdr_bytes = [0u8; MEDIA_HEADER_SIZE];
        header.encode(&mut hdr_bytes);

        let mut pkt = Vec::with_capacity(MEDIA_HEADER_SIZE + chunk.len());
        pkt.extend_from_slice(&hdr_bytes);
        pkt.extend_from_slice(chunk);
        packets.push(pkt);
    }
    packets
}

#[derive(Debug, Clone)]
pub struct ReassembledFrame {
    pub kind: MediaPacketKind,
    pub frame_id: u32,
    pub timestamp_us: u64,
    pub flags: u8,
    pub data: Vec<u8>,
}

struct InFlightFrame {
    kind: MediaPacketKind,
    flags: u8,
    timestamp_us: u64,
    chunk_count: u16,
    chunks: Vec<Option<Vec<u8>>>,
    received: u16,
}

/// Low-latency UDP frame reassembler that bounds buffering and evicts stale incomplete frames.
pub struct FrameReassembler {
    max_in_flight: usize,
    in_flight: BTreeMap<u32, InFlightFrame>,
    last_completed_frame_id: Option<u32>,
    pub dropped_frames: u64,
    pub received_packets: u64,
}

impl FrameReassembler {
    pub fn new(max_in_flight: usize) -> Self {
        Self {
            max_in_flight: max_in_flight.max(2),
            in_flight: BTreeMap::new(),
            last_completed_frame_id: None,
            dropped_frames: 0,
            received_packets: 0,
        }
    }

    pub fn push_packet(&mut self, datagram: &[u8]) -> Result<Option<ReassembledFrame>, ProtocolError> {
        let header = MediaPacketHeader::decode(datagram)?;
        self.received_packets += 1;

        if let Some(last_id) = self.last_completed_frame_id {
            if header.frame_id <= last_id {
                return Ok(None);
            }
        }

        let payload = &datagram[MEDIA_HEADER_SIZE..MEDIA_HEADER_SIZE + header.payload_len as usize];

        // Fast-path single-chunk frame
        if header.chunk_count == 1 {
            self.evict_older_than(header.frame_id);
            self.last_completed_frame_id = Some(header.frame_id);
            return Ok(Some(ReassembledFrame {
                kind: header.kind,
                frame_id: header.frame_id,
                timestamp_us: header.timestamp_us,
                flags: header.flags,
                data: payload.to_vec(),
            }));
        }

        let entry = self.in_flight.entry(header.frame_id).or_insert_with(|| InFlightFrame {
            kind: header.kind,
            flags: header.flags,
            timestamp_us: header.timestamp_us,
            chunk_count: header.chunk_count,
            chunks: vec![None; header.chunk_count as usize],
            received: 0,
        });

        let idx = header.chunk_index as usize;
        if idx < entry.chunks.len() && entry.chunks[idx].is_none() {
            entry.chunks[idx] = Some(payload.to_vec());
            entry.received += 1;
        }

        let complete = entry.received == entry.chunk_count;
        if complete {
            let frame = self.in_flight.remove(&header.frame_id).unwrap();
            self.evict_older_than(header.frame_id);
            self.last_completed_frame_id = Some(header.frame_id);

            let total_len: usize = frame
                .chunks
                .iter()
                .map(|c| c.as_ref().map_or(0, |v| v.len()))
                .sum();
            let mut data = Vec::with_capacity(total_len);
            for chunk in frame.chunks.into_iter().flatten() {
                data.extend_from_slice(&chunk);
            }
            return Ok(Some(ReassembledFrame {
                kind: frame.kind,
                frame_id: header.frame_id,
                timestamp_us: frame.timestamp_us,
                flags: frame.flags,
                data,
            }));
        }

        while self.in_flight.len() > self.max_in_flight {
            if let Some((&oldest_id, _)) = self.in_flight.iter().next() {
                self.in_flight.remove(&oldest_id);
                self.dropped_frames += 1;
            }
        }

        Ok(None)
    }

    fn evict_older_than(&mut self, frame_id: u32) {
        let stale_ids: Vec<u32> = self
            .in_flight
            .keys()
            .copied()
            .take_while(|&id| id < frame_id)
            .collect();
        for id in stale_ids {
            self.in_flight.remove(&id);
            self.dropped_frames += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fragment_and_reassemble_out_of_order() {
        let original: Vec<u8> = (0..5000).map(|i| (i % 251) as u8).collect();
        let mut packets = fragment_frame(MediaPacketKind::Video, 42, 999_000, FLAG_KEYFRAME, &original);
        assert_eq!(packets.len(), 5);
        packets.reverse();

        let mut reassembler = FrameReassembler::new(4);
        let mut result = None;
        for pkt in packets {
            if let Some(frame) = reassembler.push_packet(&pkt).unwrap() {
                result = Some(frame);
            }
        }
        let frame = result.expect("frame should complete");
        assert_eq!(frame.frame_id, 42);
        assert_eq!(frame.timestamp_us, 999_000);
        assert_eq!(frame.flags, FLAG_KEYFRAME);
        assert_eq!(frame.data, original);
        assert_eq!(reassembler.dropped_frames, 0);
    }

    #[test]
    fn stale_incomplete_frame_is_evicted_when_newer_completes() {
        let mut reassembler = FrameReassembler::new(4);
        let p1 = fragment_frame(MediaPacketKind::Video, 1, 100, 0, &vec![1u8; 3000]);
        assert!(reassembler.push_packet(&p1[0]).unwrap().is_none());

        let p2 = fragment_frame(MediaPacketKind::Video, 2, 200, FLAG_KEYFRAME, &[7u8; 100]);
        let completed = reassembler.push_packet(&p2[0]).unwrap().unwrap();
        assert_eq!(completed.frame_id, 2);
        assert_eq!(reassembler.dropped_frames, 1);
    }
}
