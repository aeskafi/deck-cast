use crate::diagnostics::{command_exists, DiagnosticReport};
use crate::traits::CaptureBackend;
use deckcast_protocol::StreamConfig;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CaptureBackendKind {
    PipeWirePortal,
    X11Shm,
    DxgiDesktopDuplication,
    ScreenCaptureKit,
    SyntheticTestPattern,
}

#[derive(Debug, Clone)]
pub struct CaptureSelection {
    pub kind: CaptureBackendKind,
    pub label: String,
    pub offset_x: i32,
    pub offset_y: i32,
}

impl CaptureBackend for CaptureSelection {
    fn name(&self) -> &'static str {
        match self.kind {
            CaptureBackendKind::PipeWirePortal => "PipeWire / XDG ScreenCast Portal",
            CaptureBackendKind::X11Shm => "X11 / XWayland SHM",
            CaptureBackendKind::DxgiDesktopDuplication => "Windows DXGI Desktop Duplication",
            CaptureBackendKind::ScreenCaptureKit => "macOS ScreenCaptureKit",
            CaptureBackendKind::SyntheticTestPattern => "Synthetic Low-Latency Test Pattern",
        }
    }

    fn is_available(&self) -> bool {
        match self.kind {
            CaptureBackendKind::SyntheticTestPattern => command_exists("ffmpeg"),
            CaptureBackendKind::X11Shm => std::env::var("DISPLAY").is_ok() && command_exists("ffmpeg"),
            CaptureBackendKind::PipeWirePortal => command_exists("gst-launch-1.0"),
            CaptureBackendKind::DxgiDesktopDuplication => cfg!(target_os = "windows"),
            CaptureBackendKind::ScreenCaptureKit => cfg!(target_os = "macos"),
        }
    }

    fn ffmpeg_input_args(&self, config: &StreamConfig) -> Vec<String> {
        match self.kind {
            CaptureBackendKind::SyntheticTestPattern => vec![
                "-re".into(),
                "-f".into(),
                "lavfi".into(),
                "-i".into(),
                format!("testsrc2=size={}x{}:rate={}", config.width, config.height, config.fps),
            ],
            CaptureBackendKind::X11Shm => {
                let display = std::env::var("DISPLAY").unwrap_or_else(|_| ":0.0".into());
                let (grab_w, grab_h) = detect_x11_capture_size(
                    config.width,
                    config.height,
                    self.offset_x,
                    self.offset_y,
                );
                let input = format!("{display}+{},{}", self.offset_x, self.offset_y);
                let mut args = vec![
                    "-f".into(),
                    "x11grab".into(),
                    "-draw_mouse".into(),
                    "1".into(),
                    "-framerate".into(),
                    config.fps.to_string(),
                ];
                if let (Some(w), Some(h)) = (grab_w, grab_h) {
                    args.extend(["-video_size".into(), format!("{w}x{h}")]);
                }
                args.extend(["-i".into(), input]);
                args
            }
            CaptureBackendKind::DxgiDesktopDuplication => vec![
                "-f".into(),
                "gdigrab".into(),
                "-framerate".into(),
                config.fps.to_string(),
                "-offset_x".into(),
                self.offset_x.to_string(),
                "-offset_y".into(),
                self.offset_y.to_string(),
                "-video_size".into(),
                format!("{}x{}", config.width, config.height),
                "-i".into(),
                "desktop".into(),
            ],
            CaptureBackendKind::ScreenCaptureKit => vec![
                "-f".into(),
                "avfoundation".into(),
                "-framerate".into(),
                config.fps.to_string(),
                "-capture_cursor".into(),
                "1".into(),
                "-i".into(),
                "1:none".into(),
            ],
            // PipeWire Portal is executed via GStreamer pipewiresrc -> stdout or falls back to XWayland/X11.
            CaptureBackendKind::PipeWirePortal => {
                let display = std::env::var("DISPLAY").unwrap_or_else(|_| ":0.0".into());
                vec![
                    "-f".into(),
                    "x11grab".into(),
                    "-framerate".into(),
                    config.fps.to_string(),
                    "-video_size".into(),
                    format!("{}x{}", config.width, config.height),
                    "-i".into(),
                    display,
                ]
            }
        }
    }
}

pub fn select_capture_backend(
    config: &StreamConfig,
    diag: &DiagnosticReport,
    offset_x: i32,
    offset_y: i32,
) -> CaptureSelection {
    if config.use_test_pattern {
        return CaptureSelection {
            kind: CaptureBackendKind::SyntheticTestPattern,
            label: "Synthetic Test Pattern".into(),
            offset_x: 0,
            offset_y: 0,
        };
    }

    #[cfg(target_os = "windows")]
    {
        return CaptureSelection {
            kind: CaptureBackendKind::DxgiDesktopDuplication,
            label: "Windows Desktop Capture".into(),
            offset_x,
            offset_y,
        };
    }

    #[cfg(target_os = "macos")]
    {
        return CaptureSelection {
            kind: CaptureBackendKind::ScreenCaptureKit,
            label: "macOS Screen Capture".into(),
            offset_x,
            offset_y,
        };
    }

    #[cfg(target_os = "linux")]
    {
        // Primary modern Wayland path when PipeWire + GStreamer pipewiresrc are both active
        if diag.pipewire_active
            && diag.gstreamer_pipewire_available
            && (diag.session_type.contains("wayland") || diag.is_gamescope)
            && std::env::var("DECKCAST_FORCE_X11").is_err()
        {
            return CaptureSelection {
                kind: CaptureBackendKind::PipeWirePortal,
                label: "PipeWire ScreenCast Portal".into(),
                offset_x,
                offset_y,
            };
        }

        if std::env::var("DISPLAY").is_ok() {
            return CaptureSelection {
                kind: CaptureBackendKind::X11Shm,
                label: "X11 / XWayland Capture".into(),
                offset_x,
                offset_y,
            };
        }

        CaptureSelection {
            kind: CaptureBackendKind::SyntheticTestPattern,
            label: "Synthetic Test Pattern (Headless Fallback)".into(),
            offset_x: 0,
            offset_y: 0,
        }
    }
}

/// Detect the active X11 root/screen dimensions so `x11grab` never fails with
/// "Capture area outside the screen size" when the Receiver requests a larger
/// resolution (e.g. 1080p) than the Host display (e.g. Steam Deck 1280x800).
fn detect_x11_capture_size(
    requested_w: u32,
    requested_h: u32,
    offset_x: i32,
    offset_y: i32,
) -> (Option<u32>, Option<u32>) {
    #[cfg(target_os = "linux")]
    {
        if let Ok(out) = std::process::Command::new("xrandr").arg("--query").output() {
            if out.status.success() {
                let text = String::from_utf8_lossy(&out.stdout);
                // First try matching the current virtual framebuffer ("Screen 0: ... current W x H")
                if let Some(first_line) = text.lines().next() {
                    if let Some(pos) = first_line.find("current ") {
                        let rest = &first_line[pos + 8..];
                        let parts: Vec<&str> = rest.split_whitespace().collect();
                        if parts.len() >= 3 && parts[1] == "x" {
                            if let (Ok(fb_w), Ok(fb_h)) = (
                                parts[0].parse::<u32>(),
                                parts[2].trim_end_matches(',').parse::<u32>(),
                            ) {
                                let avail_w = fb_w.saturating_sub(offset_x.max(0) as u32);
                                let avail_h = fb_h.saturating_sub(offset_y.max(0) as u32);
                                if avail_w >= 64 && avail_h >= 64 {
                                    // In Mirror mode (offset 0,0), grab full primary monitor/FB and scale cleanly
                                    if offset_x == 0 && offset_y == 0 {
                                        return (Some(avail_w), Some(avail_h));
                                    }
                                    return (
                                        Some(requested_w.min(avail_w)),
                                        Some(requested_h.min(avail_h)),
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }
        // Omit -video_size if xrandr isn't available so ffmpeg grabs full root window automatically
        let _ = (requested_w, requested_h, offset_x, offset_y);
        (None, None)
    }
    #[cfg(not(target_os = "linux"))]
    {
        (Some(requested_w), Some(requested_h))
    }
}
