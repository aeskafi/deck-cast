use crate::diagnostics::DiagnosticReport;
use crate::traits::CodecBackend;
use deckcast_protocol::{StreamConfig, VideoCodec};

#[derive(Debug, Clone)]
pub struct EncoderSelection {
    pub ffmpeg_encoder: String,
    pub codec: VideoCodec,
    pub hw_accelerated: bool,
    pub vaapi_node: Option<String>,
    pub vaapi_supports_bitrate: bool,
    pub display_label: String,
}

impl CodecBackend for EncoderSelection {
    fn name(&self) -> &str {
        &self.display_label
    }

    fn is_hardware(&self) -> bool {
        self.hw_accelerated
    }

    fn ffmpeg_encode_args(&self, config: &StreamConfig) -> Vec<String> {
        // Ensure even dimensions required by YUV420P/NV12 hardware encoders
        let out_w = (config.width & !1).max(64);
        let out_h = (config.height & !1).max(64);
        // Use Lanczos high-acuity scaling for Desktop/Coding (razor-sharp text) and crisp bicubic otherwise
        let scale_flags = match config.preset {
            deckcast_protocol::QualityPreset::DesktopCoding => {
                "lanczos+accurate_rnd+full_chroma_int"
            }
            deckcast_protocol::QualityPreset::Gaming => "bilinear",
            _ => "bicubic+accurate_rnd",
        };
        // Aspect-preserving fit + black padding so 16:10 Steam Deck never stretches on 16:9 laptops
        let fit_scale = format!(
            "scale={out_w}:{out_h}:flags={scale_flags}:force_original_aspect_ratio=decrease,pad={out_w}:{out_h}:(ow-iw)/2:(oh-ih)/2"
        );
        let bitrate = format!("{}k", config.bitrate_kbps);
        let maxrate = format!("{}k", (config.bitrate_kbps as f32 * 1.15) as u32);
        let bufsize = format!("{}k", (config.bitrate_kbps / 2).max(1000));
        // Short GOP (max 30 frames = 0.5s at 60fps) gives fast recovery over Wi-Fi UDP
        let gop = config.gop_frames.clamp(15, 30).to_string();

        let mut args = Vec::new();
        if self.ffmpeg_encoder.ends_with("_vaapi") {
            args.extend([
                "-vf".into(),
                format!("{fit_scale},format=nv12,hwupload"),
                "-c:v".into(),
                self.ffmpeg_encoder.clone(),
                "-async_depth".into(),
                "1".into(),
                "-idr_interval".into(),
                "0".into(),
                "-bf".into(),
                "0".into(),
                "-g".into(),
                gop,
            ]);
            if self.vaapi_supports_bitrate {
                args.extend([
                    "-b:v".into(),
                    bitrate,
                    "-maxrate".into(),
                    maxrate,
                    "-bufsize".into(),
                    bufsize,
                ]);
            } else {
                // CQP-only VA-API drivers: map requested bitrate smoothly to quantization quality
                let qp = if config.bitrate_kbps >= 24_000 {
                    "18"
                } else if config.bitrate_kbps >= 15_000 {
                    "21"
                } else if config.bitrate_kbps >= 8_000 {
                    "24"
                } else {
                    "27"
                };
                args.extend(["-qp".into(), qp.into()]);
            }
        } else if self.ffmpeg_encoder.ends_with("_nvenc") {
            args.extend([
                "-vf".into(),
                format!("{fit_scale},format=yuv420p"),
                "-c:v".into(),
                self.ffmpeg_encoder.clone(),
                "-preset".into(),
                "p1".into(),
                "-tune".into(),
                "ull".into(),
                "-zerolatency".into(),
                "1".into(),
                "-bf".into(),
                "0".into(),
                "-g".into(),
                gop,
                "-b:v".into(),
                bitrate,
                "-maxrate".into(),
                maxrate,
                "-bufsize".into(),
                bufsize,
            ]);
        } else if self.ffmpeg_encoder.ends_with("_videotoolbox") {
            args.extend([
                "-vf".into(),
                format!("{fit_scale},format=nv12"),
                "-c:v".into(),
                self.ffmpeg_encoder.clone(),
                "-realtime".into(),
                "true".into(),
                "-allow_sw".into(),
                "1".into(),
                "-bf".into(),
                "0".into(),
                "-g".into(),
                gop,
                "-b:v".into(),
                bitrate,
            ]);
        } else if self.ffmpeg_encoder == "libx265" {
            args.extend([
                "-vf".into(),
                format!("{fit_scale},format=yuv420p"),
                "-c:v".into(),
                "libx265".into(),
                "-preset".into(),
                "ultrafast".into(),
                "-tune".into(),
                "zerolatency".into(),
                "-x265-params".into(),
                format!("bframes=0:keyint={gop}:repeat-headers=1:log-level=error"),
                "-b:v".into(),
                bitrate,
            ]);
        } else {
            // libx264 ultra-low-latency software encoder with repeat-headers for instant UDP recovery
            args.extend([
                "-vf".into(),
                format!("{fit_scale},format=yuv420p"),
                "-c:v".into(),
                "libx264".into(),
                "-preset".into(),
                "ultrafast".into(),
                "-tune".into(),
                "zerolatency".into(),
                "-profile:v".into(),
                "baseline".into(),
                "-x264-params".into(),
                format!("repeat-headers=1:annexb=1:sliced-threads=1:keyint={gop}:min-keyint={gop}:scenecut=0"),
                "-bf".into(),
                "0".into(),
                "-g".into(),
                gop.clone(),
                "-keyint_min".into(),
                gop,
                "-sc_threshold".into(),
                "0".into(),
                "-b:v".into(),
                bitrate,
                "-maxrate".into(),
                maxrate,
                "-bufsize".into(),
                bufsize,
            ]);
        }

        let fmt = match self.codec {
            VideoCodec::H264 => "h264",
            VideoCodec::Hevc => "hevc",
        };
        args.extend([
            "-f".into(),
            fmt.into(),
            "-flush_packets".into(),
            "1".into(),
            "pipe:1".into(),
        ]);
        args
    }
}

pub fn select_encoder(codec: VideoCodec, diag: &DiagnosticReport) -> EncoderSelection {
    let preferred: &[&str] = match codec {
        VideoCodec::H264 => &[
            "h264_vaapi",
            "h264_nvenc",
            "h264_videotoolbox",
            "h264_amf",
            "h264_qsv",
            "h264_mf",
        ],
        VideoCodec::Hevc => &[
            "hevc_vaapi",
            "hevc_nvenc",
            "hevc_videotoolbox",
            "hevc_amf",
            "hevc_qsv",
            "hevc_mf",
        ],
    };

    for &cand in preferred {
        if diag.working_hw_encoders.iter().any(|e| e == cand) {
            let label = match cand {
                "h264_vaapi" => "H.264 VA-API (HW)",
                "hevc_vaapi" => "HEVC VA-API (HW)",
                "h264_nvenc" => "H.264 NVENC (HW)",
                "hevc_nvenc" => "HEVC NVENC (HW)",
                "h264_videotoolbox" => "H.264 VideoToolbox (HW)",
                "hevc_videotoolbox" => "HEVC VideoToolbox (HW)",
                _ => cand,
            };
            return EncoderSelection {
                ffmpeg_encoder: cand.to_string(),
                codec,
                hw_accelerated: true,
                vaapi_node: diag.vaapi_render_node.clone(),
                vaapi_supports_bitrate: diag.vaapi_supports_bitrate,
                display_label: label.to_string(),
            };
        }
    }

    match codec {
        VideoCodec::H264 => EncoderSelection {
            ffmpeg_encoder: "libx264".into(),
            codec,
            hw_accelerated: false,
            vaapi_node: None,
            vaapi_supports_bitrate: false,
            display_label: "H.264 Software (libx264)".into(),
        },
        VideoCodec::Hevc => EncoderSelection {
            ffmpeg_encoder: "libx265".into(),
            codec,
            hw_accelerated: false,
            vaapi_node: None,
            vaapi_supports_bitrate: false,
            display_label: "HEVC Software (libx265)".into(),
        },
    }
}

#[derive(Debug, Clone)]
pub struct DecoderSelection {
    pub hwaccel: Option<String>,
    pub vaapi_node: Option<String>,
    pub hw_accelerated: bool,
    pub display_label: String,
}

pub fn select_decoder(codec: VideoCodec, diag: &DiagnosticReport) -> DecoderSelection {
    for accel in ["vaapi", "cuda", "videotoolbox", "d3d11va", "dxva2", "qsv"] {
        if diag.working_hw_decoders.iter().any(|d| d == accel) {
            return DecoderSelection {
                hwaccel: Some(accel.to_string()),
                vaapi_node: diag.vaapi_render_node.clone(),
                hw_accelerated: true,
                display_label: format!("{} {} (HW)", codec.display_name(), accel.to_uppercase()),
            };
        }
    }

    DecoderSelection {
        hwaccel: None,
        vaapi_node: None,
        hw_accelerated: false,
        display_label: format!("{} Software", codec.display_name()),
    }
}

#[derive(Debug, Clone)]
pub struct EncodedAccessUnit {
    pub data: Vec<u8>,
    pub is_keyframe: bool,
}

/// Splits an Annex-B H.264 / HEVC byte stream into complete frame Access Units,
/// attaching SPS/PPS/VPS parameter sets to their following keyframe slice so each
/// UDP frame is independently decodable.
pub struct AnnexBFrameSplitter {
    codec: VideoCodec,
    buf: Vec<u8>,
    pending_au: Vec<u8>,
    pending_has_vcl: bool,
    pending_is_keyframe: bool,
}

impl AnnexBFrameSplitter {
    pub fn new(codec: VideoCodec) -> Self {
        Self {
            codec,
            buf: Vec::with_capacity(256 * 1024),
            pending_au: Vec::with_capacity(128 * 1024),
            pending_has_vcl: false,
            pending_is_keyframe: false,
        }
    }

    pub fn push_bytes(&mut self, data: &[u8]) -> Vec<EncodedAccessUnit> {
        self.buf.extend_from_slice(data);
        let mut out = Vec::new();

        let positions = find_start_codes(&self.buf);
        if positions.len() < 2 {
            return out;
        }

        for w in positions.windows(2) {
            let (start, sc_len) = w[0];
            let (next_start, _) = w[1];
            let nalu = &self.buf[start..next_start];
            if nalu.len() <= sc_len {
                continue;
            }
            let header_byte = nalu[sc_len];
            let (is_vcl, is_idr, is_param_set) = classify_nalu(self.codec, header_byte);

            // Start a new Access Unit when parameter sets or a new slice arrive after an existing VCL slice.
            if self.pending_has_vcl && (is_param_set || is_vcl) {
                let completed = std::mem::take(&mut self.pending_au);
                out.push(EncodedAccessUnit {
                    data: completed,
                    is_keyframe: self.pending_is_keyframe,
                });
                self.pending_has_vcl = false;
                self.pending_is_keyframe = false;
            }

            self.pending_au.extend_from_slice(nalu);
            if is_vcl {
                self.pending_has_vcl = true;
            }
            if is_idr {
                self.pending_is_keyframe = true;
            }
        }

        let keep_from = positions.last().unwrap().0;
        let last_sc_len = positions.last().unwrap().1;
        // Peek the trailing NALU header to emit any completed Access Unit immediately
        // without waiting an extra frame (cuts 1 frame of latency).
        if self.pending_has_vcl && keep_from + last_sc_len < self.buf.len() {
            let next_hdr = self.buf[keep_from + last_sc_len];
            let (next_is_vcl, _, next_is_param) = classify_nalu(self.codec, next_hdr);
            if next_is_vcl || next_is_param {
                let completed = std::mem::take(&mut self.pending_au);
                out.push(EncodedAccessUnit {
                    data: completed,
                    is_keyframe: self.pending_is_keyframe,
                });
                self.pending_has_vcl = false;
                self.pending_is_keyframe = false;
            }
        }
        self.buf.drain(0..keep_from);
        out
    }

    pub fn flush(&mut self) -> Option<EncodedAccessUnit> {
        if !self.buf.is_empty() {
            self.pending_au.extend_from_slice(&self.buf);
            self.buf.clear();
        }
        if !self.pending_au.is_empty() {
            let completed = std::mem::take(&mut self.pending_au);
            let is_key = self.pending_is_keyframe;
            self.pending_has_vcl = false;
            self.pending_is_keyframe = false;
            Some(EncodedAccessUnit {
                data: completed,
                is_keyframe: is_key,
            })
        } else {
            None
        }
    }
}

fn find_start_codes(buf: &[u8]) -> Vec<(usize, usize)> {
    let mut res = Vec::new();
    let mut i = 0;
    while i + 3 < buf.len() {
        if buf[i] == 0 && buf[i + 1] == 0 {
            if buf[i + 2] == 1 {
                res.push((i, 3));
                i += 3;
                continue;
            } else if i + 3 < buf.len() && buf[i + 2] == 0 && buf[i + 3] == 1 {
                res.push((i, 4));
                i += 4;
                continue;
            }
        }
        i += 1;
    }
    res
}

fn classify_nalu(codec: VideoCodec, header_byte: u8) -> (bool, bool, bool) {
    match codec {
        VideoCodec::H264 => {
            let nalu_type = header_byte & 0x1F;
            let is_vcl = (1..=5).contains(&nalu_type);
            let is_idr = nalu_type == 5;
            let is_param = matches!(nalu_type, 6 | 7 | 8 | 9);
            (is_vcl, is_idr, is_param)
        }
        VideoCodec::Hevc => {
            let nalu_type = (header_byte >> 1) & 0x3F;
            let is_vcl = nalu_type <= 31;
            let is_idr = matches!(nalu_type, 19 | 20 | 21);
            let is_param = matches!(nalu_type, 32 | 33 | 34 | 35);
            (is_vcl, is_idr, is_param)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_h264_sps_pps_idr_and_pframe() {
        let mut splitter = AnnexBFrameSplitter::new(VideoCodec::H264);
        let mut stream = Vec::new();
        // SPS (7), PPS (8), IDR (5)
        stream.extend_from_slice(&[0, 0, 0, 1, 0x67, 0x42, 0x00, 0x1f]);
        stream.extend_from_slice(&[0, 0, 0, 1, 0x68, 0xce, 0x3c, 0x80]);
        stream.extend_from_slice(&[0, 0, 0, 1, 0x65, 0x88, 0x84, 0x01]);
        // Non-IDR slice (1)
        stream.extend_from_slice(&[0, 0, 0, 1, 0x41, 0x9a, 0x22, 0x33]);
        // Another slice to force emitting previous AU
        stream.extend_from_slice(&[0, 0, 0, 1, 0x41, 0x9a, 0x44, 0x55]);

        let aus = splitter.push_bytes(&stream);
        assert_eq!(aus.len(), 2);
        assert!(aus[0].is_keyframe);
        assert!(!aus[1].is_keyframe);
        let tail = splitter.flush().unwrap();
        assert!(!tail.is_keyframe);
    }
}
