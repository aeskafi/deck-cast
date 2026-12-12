use deckcast_protocol::DeviceCapabilities;
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::process::Command;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiagnosticStatus {
    Ok,
    Warn,
    Missing,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiagnosticCheck {
    pub id: String,
    pub title: String,
    pub status: DiagnosticStatus,
    pub detail: String,
    pub fix_tip: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct DiagnosticReport {
    pub os_name: String,
    pub is_steamos: bool,
    pub is_gamescope: bool,
    pub session_type: String,
    pub ffmpeg_available: bool,
    pub gstreamer_available: bool,
    pub gstreamer_pipewire_available: bool,
    pub vaapi_render_node: Option<String>,
    pub vaapi_supports_bitrate: bool,
    pub working_hw_encoders: Vec<String>,
    pub working_hw_decoders: Vec<String>,
    pub pipewire_active: bool,
    pub audio_available: bool,
    pub uinput_writable: bool,
    pub checks: Vec<DiagnosticCheck>,
}

impl DiagnosticReport {
    pub fn best_hw_encoder_label(&self) -> String {
        self.working_hw_encoders
            .first()
            .cloned()
            .unwrap_or_else(|| "Software (libx264)".into())
    }

    pub fn to_capabilities(&self, supports_virtual_display: bool) -> DeviceCapabilities {
        DeviceCapabilities {
            hw_encoders: self.working_hw_encoders.clone(),
            hw_decoders: self.working_hw_decoders.clone(),
            supports_virtual_display,
            supports_audio: self.audio_available,
            supports_input_forwarding: self.uinput_writable || command_exists("xdotool") || command_exists("gdbus"),
            session_type: self.session_type.clone(),
        }
    }
}

pub fn command_exists(bin: &str) -> bool {
    Command::new("which")
        .arg(bin)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

fn detect_os_pretty_name() -> (String, bool) {
    #[cfg(target_os = "linux")]
    {
        if let Ok(text) = std::fs::read_to_string("/etc/os-release") {
            let mut pretty = None;
            let mut is_steamos = false;
            for line in text.lines() {
                if let Some(v) = line.strip_prefix("PRETTY_NAME=") {
                    pretty = Some(v.trim_matches('"').to_string());
                }
                if line.to_ascii_lowercase().contains("steamos") {
                    is_steamos = true;
                }
            }
            return (pretty.unwrap_or_else(|| "Linux".into()), is_steamos);
        }
        ("Linux".into(), false)
    }
    #[cfg(target_os = "windows")]
    {
        ("Windows".into(), false)
    }
    #[cfg(target_os = "macos")]
    {
        ("macOS".into(), false)
    }
}

fn detect_vaapi_render_node() -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        for idx in 128..136 {
            let path = format!("/dev/dri/renderD{idx}");
            if Path::new(&path).exists() {
                return Some(path);
            }
        }
        None
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

fn list_ffmpeg_encoders() -> String {
    Command::new("ffmpeg")
        .args(["-hide_banner", "-encoders"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        .unwrap_or_default()
}

fn list_ffmpeg_hwaccels() -> Vec<String> {
    let out = Command::new("ffmpeg")
        .args(["-hide_banner", "-hwaccels"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        .unwrap_or_default();
    out.lines()
        .skip(1)
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
        .collect()
}

/// Test whether a VA-API encoder accepts bitrate-controlled mode (`-b:v`) vs CQP-only (`-qp`).
/// Uses 256x256 so AMD VCN (Steam Deck OLED) minimum surface size requirements are satisfied.
fn probe_vaapi_bitrate_mode(encoder: &str, vaapi_node: &str) -> bool {
    Command::new("ffmpeg")
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-vaapi_device",
            vaapi_node,
            "-f",
            "lavfi",
            "-i",
            "color=c=black:s=256x256:r=30:d=0.1",
            "-vf",
            "format=nv12,hwupload",
            "-c:v",
            encoder,
            "-b:v",
            "2000k",
            "-bf",
            "0",
            "-frames:v",
            "1",
            "-f",
            "null",
            "-",
        ])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// Actually test-decode a 256x256 H.264 stream to RGBA with the requested hwaccel
/// so Receivers never get stuck on a black screen due to missing decode profiles.
fn probe_decoder_works(hwaccel: &str, vaapi_node: Option<&str>) -> bool {
    let sample = Command::new("ffmpeg")
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=c=blue:s=256x256:r=30:d=0.1",
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-frames:v",
            "2",
            "-f",
            "h264",
            "pipe:1",
        ])
        .output();
    let Ok(sample_out) = sample else {
        return false;
    };
    if !sample_out.status.success() || sample_out.stdout.is_empty() {
        return false;
    }

    let mut dec = Command::new("ffmpeg");
    dec.args(["-hide_banner", "-loglevel", "error", "-hwaccel", hwaccel]);
    if hwaccel == "vaapi" {
        let Some(node) = vaapi_node else {
            return false;
        };
        dec.args(["-hwaccel_device", node]);
    }
    dec.args([
        "-f",
        "h264",
        "-i",
        "pipe:0",
        "-f",
        "rawvideo",
        "-pix_fmt",
        "rgba",
        "-frames:v",
        "1",
        "pipe:1",
    ])
    .stdin(std::process::Stdio::piped())
    .stdout(std::process::Stdio::piped())
    .stderr(std::process::Stdio::null());

    let Ok(mut child) = dec.spawn() else {
        return false;
    };
    if let Some(mut stdin) = child.stdin.take() {
        use std::io::Write;
        let _ = stdin.write_all(&sample_out.stdout);
    }
    child
        .wait_with_output()
        .map(|o| o.status.success() && o.stdout.len() >= 256 * 256 * 4)
        .unwrap_or(false)
}

/// Actually test-encode a 256x256 frame (satisfies AMD VCN / Steam Deck minimum resolution).
fn probe_encoder_works(encoder: &str, vaapi_node: Option<&str>) -> bool {
    let mut cmd = Command::new("ffmpeg");
    cmd.args(["-hide_banner", "-loglevel", "error"]);
    if encoder.ends_with("_vaapi") {
        let Some(node) = vaapi_node else {
            return false;
        };
        cmd.args([
            "-vaapi_device",
            node,
            "-f",
            "lavfi",
            "-i",
            "color=c=black:s=256x256:r=30:d=0.1",
            "-vf",
            "format=nv12,hwupload",
            "-c:v",
            encoder,
            "-qp",
            "22",
            "-bf",
            "0",
            "-frames:v",
            "1",
            "-f",
            "null",
            "-",
        ]);
    } else {
        cmd.args([
            "-f",
            "lavfi",
            "-i",
            "color=c=black:s=256x256:r=30:d=0.1",
            "-c:v",
            encoder,
            "-frames:v",
            "1",
            "-f",
            "null",
            "-",
        ]);
    }
    cmd.output().map(|o| o.status.success()).unwrap_or(false)
}

fn check_pipewire_active() -> bool {
    #[cfg(target_os = "linux")]
    {
        if let Ok(xdg) = std::env::var("XDG_RUNTIME_DIR") {
            if Path::new(&format!("{xdg}/pipewire-0")).exists() {
                return true;
            }
        }
        Command::new("pw-cli")
            .arg("info")
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

fn check_uinput_writable() -> bool {
    #[cfg(target_os = "linux")]
    {
        std::fs::OpenOptions::new()
            .write(true)
            .open("/dev/uinput")
            .is_ok()
    }
    #[cfg(not(target_os = "linux"))]
    {
        true
    }
}

pub fn run_system_diagnostics() -> DiagnosticReport {
    let (os_name, is_steamos) = detect_os_pretty_name();
    let is_gamescope = std::env::var("GAMESCOPE_WAYLAND_DISPLAY").is_ok()
        || std::env::var("STEAM_GAMEPADUI").is_ok();
    let session_type = if is_gamescope {
        "gamescope (SteamOS Gaming Mode)".to_string()
    } else {
        std::env::var("XDG_SESSION_TYPE").unwrap_or_else(|_| {
            if std::env::var("WAYLAND_DISPLAY").is_ok() {
                "wayland".into()
            } else if std::env::var("DISPLAY").is_ok() {
                "x11".into()
            } else {
                "headless".into()
            }
        })
    };

    let ffmpeg_available = command_exists("ffmpeg");
    let gstreamer_available = command_exists("gst-launch-1.0");
    let gstreamer_pipewire_available = gstreamer_available
        && Command::new("gst-inspect-1.0")
            .arg("pipewiresrc")
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
    let vaapi_render_node = detect_vaapi_render_node();

    let mut working_hw_encoders = Vec::new();
    let mut working_hw_decoders = Vec::new();
    let mut vaapi_supports_bitrate = false;

    if ffmpeg_available {
        let enc_list = list_ffmpeg_encoders();
        let candidates: &[&str] = if cfg!(target_os = "macos") {
            &["h264_videotoolbox", "hevc_videotoolbox"]
        } else if cfg!(target_os = "windows") {
            &["h264_nvenc", "hevc_nvenc", "h264_amf", "h264_qsv", "h264_mf"]
        } else {
            &["h264_vaapi", "hevc_vaapi", "h264_nvenc", "hevc_nvenc"]
        };

        for &cand in candidates {
            if enc_list.contains(cand) && probe_encoder_works(cand, vaapi_render_node.as_deref()) {
                working_hw_encoders.push(cand.to_string());
                if cand == "h264_vaapi" {
                    if let Some(ref node) = vaapi_render_node {
                        vaapi_supports_bitrate = probe_vaapi_bitrate_mode(cand, node);
                    }
                }
            }
        }

        let hwaccels = list_ffmpeg_hwaccels();
        for accel in ["vaapi", "cuda", "videotoolbox", "d3d11va", "dxva2", "qsv"] {
            if hwaccels.iter().any(|a| a == accel) {
                if accel == "vaapi" && vaapi_render_node.is_none() {
                    continue;
                }
                if probe_decoder_works(accel, vaapi_render_node.as_deref()) {
                    working_hw_decoders.push(accel.to_string());
                }
            }
        }
    }

    let pipewire_active = check_pipewire_active();
    let audio_available = pipewire_active
        || command_exists("pactl")
        || command_exists("pw-play")
        || command_exists("paplay")
        || command_exists("ffplay");
    let uinput_writable = check_uinput_writable();

    let mut checks = Vec::new();

    // 1. Media engine
    checks.push(if ffmpeg_available {
        DiagnosticCheck {
            id: "media_engine".into(),
            title: "Media Engine (FFmpeg)".into(),
            status: DiagnosticStatus::Ok,
            detail: if gstreamer_pipewire_available {
                "FFmpeg + GStreamer PipeWire detected".into()
            } else {
                "FFmpeg detected and ready".into()
            },
            fix_tip: None,
        }
    } else {
        DiagnosticCheck {
            id: "media_engine".into(),
            title: "Media Engine (FFmpeg)".into(),
            status: DiagnosticStatus::Missing,
            detail: "ffmpeg binary not found in PATH".into(),
            fix_tip: Some("Debian: sudo apt install ffmpeg | SteamOS: use the bundled DeckCast AppImage".into()),
        }
    });

    // 2. Hardware video acceleration
    checks.push(if !working_hw_encoders.is_empty() {
        DiagnosticCheck {
            id: "hw_codec".into(),
            title: "Hardware Video Acceleration".into(),
            status: DiagnosticStatus::Ok,
            detail: format!("Active: {}", working_hw_encoders.join(", ")),
            fix_tip: None,
        }
    } else {
        DiagnosticCheck {
            id: "hw_codec".into(),
            title: "Hardware Video Acceleration".into(),
            status: DiagnosticStatus::Warn,
            detail: "No verified HW encoder; automatic fallback to low-latency software libx264".into(),
            fix_tip: Some(
                "Debian Intel/AMD: sudo apt install mesa-va-drivers intel-media-va-driver vainfo && sudo usermod -aG render,video $USER".into(),
            ),
        }
    });

    // 3. Display capture / PipeWire
    checks.push(if pipewire_active {
        DiagnosticCheck {
            id: "pipewire".into(),
            title: "PipeWire / ScreenCast".into(),
            status: DiagnosticStatus::Ok,
            detail: format!("PipeWire active ({session_type})"),
            fix_tip: None,
        }
    } else if std::env::var("DISPLAY").is_ok() {
        DiagnosticCheck {
            id: "pipewire".into(),
            title: "Display Capture".into(),
            status: DiagnosticStatus::Warn,
            detail: format!("PipeWire socket not detected; using X11/XWayland capture ({session_type})"),
            fix_tip: Some("For Wayland ScreenCast Portal: ensure xdg-desktop-portal and pipewire are running".into()),
        }
    } else {
        DiagnosticCheck {
            id: "pipewire".into(),
            title: "Display Capture".into(),
            status: DiagnosticStatus::Warn,
            detail: format!("Headless session ({session_type}); Synthetic Test Pattern mode available"),
            fix_tip: Some("Launch inside Desktop/Gaming Mode or pass --test-pattern for CLI benchmarks".into()),
        }
    });

    // 4. Audio forwarding
    checks.push(if audio_available {
        DiagnosticCheck {
            id: "audio".into(),
            title: "System Audio Pipeline".into(),
            status: DiagnosticStatus::Ok,
            detail: "PipeWire/PulseAudio playback & capture ready".into(),
            fix_tip: None,
        }
    } else {
        DiagnosticCheck {
            id: "audio".into(),
            title: "System Audio Pipeline".into(),
            status: DiagnosticStatus::Warn,
            detail: "No PipeWire/PulseAudio utility found".into(),
            fix_tip: Some("Debian: sudo apt install pipewire-audio pulseaudio-utils".into()),
        }
    });

    // 5. Optional Input forwarding
    checks.push(if uinput_writable {
        DiagnosticCheck {
            id: "input".into(),
            title: "Remote Input Forwarding".into(),
            status: DiagnosticStatus::Ok,
            detail: "/dev/uinput writable — native low-latency mouse & keyboard injection ready".into(),
            fix_tip: None,
        }
    } else {
        DiagnosticCheck {
            id: "input".into(),
            title: "Remote Input Forwarding".into(),
            status: DiagnosticStatus::Warn,
            detail: "/dev/uinput requires input group permission (optional — only needed when controlling Host)".into(),
            fix_tip: Some("Debian: sudo usermod -aG input $USER && echo 'KERNEL==\"uinput\", MODE=\"0660\", GROUP=\"input\"' | sudo tee /etc/udev/rules.d/99-deckcast-uinput.rules".into()),
        }
    });

    DiagnosticReport {
        os_name,
        is_steamos,
        is_gamescope,
        session_type,
        ffmpeg_available,
        gstreamer_available,
        gstreamer_pipewire_available,
        vaapi_render_node,
        vaapi_supports_bitrate,
        working_hw_encoders,
        working_hw_decoders,
        pipewire_active,
        audio_available,
        uinput_writable,
        checks,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diagnostics_runs_and_populates_checks() {
        let report = run_system_diagnostics();
        assert!(!report.os_name.is_empty());
        assert!(report.checks.len() >= 5);
    }
}
