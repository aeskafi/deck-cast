use anyhow::{anyhow, Result};
use deckcast_protocol::DisplayMode;
use serde::{Deserialize, Serialize};
use std::process::Command;
use tracing::{info, warn};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DisplayInfo {
    pub id: String,
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub refresh_hz: u32,
    pub x: i32,
    pub y: i32,
    pub primary: bool,
    pub is_virtual: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VirtualDisplayHandle {
    pub id: String,
    pub output_name: String,
    pub width: u32,
    pub height: u32,
    pub offset_x: i32,
    pub offset_y: i32,
    pub backend_name: String,
}

#[derive(Debug, Clone)]
pub enum ExtendedDisplayOutcome {
    Created(VirtualDisplayHandle),
    FallbackToMirror {
        display_mode: DisplayMode,
        reason: String,
    },
}

/// Platform trait for virtual external display creation (KDE KWin, X11 RandR, Windows IddCx, macOS CGVirtualDisplay).
pub trait VirtualDisplayBackend: Send + Sync {
    fn name(&self) -> &'static str;
    fn is_supported(&self) -> bool;
    fn create_virtual_display(
        &mut self,
        width: u32,
        height: u32,
        refresh_hz: u32,
    ) -> Result<VirtualDisplayHandle>;
    fn destroy_virtual_display(&mut self, handle: &VirtualDisplayHandle) -> Result<()>;
}

pub fn list_displays() -> Vec<DisplayInfo> {
    #[cfg(target_os = "linux")]
    {
        if let Some(kde) = list_kde_displays() {
            if !kde.is_empty() {
                return kde;
            }
        }
        if let Some(x11) = list_xrandr_displays() {
            if !x11.is_empty() {
                return x11;
            }
        }
    }

    vec![DisplayInfo {
        id: "primary-0".into(),
        name: "Primary Display".into(),
        width: 1280,
        height: 800,
        refresh_hz: 60,
        x: 0,
        y: 0,
        primary: true,
        is_virtual: false,
    }]
}

#[cfg(target_os = "linux")]
fn list_kde_displays() -> Option<Vec<DisplayInfo>> {
    let out = Command::new("kscreen-doctor").arg("-j").output().ok()?;
    if !out.status.success() {
        return None;
    }
    let val: serde_json::Value = serde_json::from_slice(&out.stdout).ok()?;
    let outputs = val.get("outputs")?.as_array()?;
    let mut list = Vec::new();
    for o in outputs {
        if !o.get("connected").and_then(|v| v.as_bool()).unwrap_or(false) {
            continue;
        }
        if !o.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true) {
            continue;
        }
        let name = o
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("Display")
            .to_string();
        let width = o
            .pointer("/size/width")
            .and_then(|v| v.as_u64())
            .unwrap_or(1280) as u32;
        let height = o
            .pointer("/size/height")
            .and_then(|v| v.as_u64())
            .unwrap_or(800) as u32;
        let x = o.pointer("/pos/x").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
        let y = o.pointer("/pos/y").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
        let primary = o.get("primary").and_then(|v| v.as_bool()).unwrap_or(false);
        list.push(DisplayInfo {
            id: o
                .get("id")
                .map(|v| v.to_string())
                .unwrap_or_else(|| name.clone()),
            name: name.clone(),
            width,
            height,
            refresh_hz: 60,
            x,
            y,
            primary,
            is_virtual: name.to_ascii_lowercase().contains("virtual"),
        });
    }
    Some(list)
}

#[cfg(target_os = "linux")]
fn list_xrandr_displays() -> Option<Vec<DisplayInfo>> {
    let out = Command::new("xrandr").arg("--query").output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut list = Vec::new();
    for line in text.lines() {
        if !line.contains(" connected") {
            continue;
        }
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.is_empty() {
            continue;
        }
        let name = parts[0].to_string();
        let primary = parts.contains(&"primary");
        for token in &parts {
            // Match geometry like 1920x1080+0+0
            if token.contains('x') && token.contains('+') {
                let mut split_plus = token.split('+');
                let res = split_plus.next().unwrap_or("");
                let x = split_plus
                    .next()
                    .and_then(|s| s.parse::<i32>().ok())
                    .unwrap_or(0);
                let y = split_plus
                    .next()
                    .and_then(|s| s.parse::<i32>().ok())
                    .unwrap_or(0);
                if let Some((w_s, h_s)) = res.split_once('x') {
                    if let (Ok(width), Ok(height)) = (w_s.parse::<u32>(), h_s.parse::<u32>()) {
                        list.push(DisplayInfo {
                            id: name.clone(),
                            name: name.clone(),
                            width,
                            height,
                            refresh_hz: 60,
                            x,
                            y,
                            primary,
                            is_virtual: name.to_ascii_lowercase().contains("virtual"),
                        });
                        break;
                    }
                }
            }
        }
    }
    Some(list)
}

/// KDE Plasma / KWin virtual display adapter (SteamOS Desktop Mode & Debian KDE).
pub struct KdeVirtualDisplayBackend;

impl VirtualDisplayBackend for KdeVirtualDisplayBackend {
    fn name(&self) -> &'static str {
        "KDE KWin Virtual Output"
    }

    fn is_supported(&self) -> bool {
        if std::env::var("GAMESCOPE_WAYLAND_DISPLAY").is_ok() {
            return false;
        }
        let is_kde = std::env::var("XDG_CURRENT_DESKTOP")
            .map(|v| v.to_ascii_lowercase().contains("kde"))
            .unwrap_or(false);
        is_kde
            && Command::new("kscreen-doctor")
                .arg("--version")
                .output()
                .map(|o| o.status.success())
                .unwrap_or(false)
    }

    fn create_virtual_display(
        &mut self,
        width: u32,
        height: u32,
        refresh_hz: u32,
    ) -> Result<VirtualDisplayHandle> {
        let displays = list_displays();
        let right_edge = displays
            .iter()
            .map(|d| d.x + d.width as i32)
            .max()
            .unwrap_or(1280);

        // KDE Plasma 6 kscreen-doctor virtual output check / creation
        let mode_spec = format!("{width}x{height}@{refresh_hz}");
        let output_name = "Virtual-DeckCast".to_string();
        let status = Command::new("kscreen-doctor")
            .args([
                &format!("output.{output_name}.enable"),
                &format!("output.{output_name}.mode.{mode_spec}"),
                &format!("output.{output_name}.position.{right_edge},0"),
            ])
            .output();

        match status {
            Ok(out) if out.status.success() => {
                info!("Created KDE virtual output {output_name} ({mode_spec}) at +{right_edge},0");
                Ok(VirtualDisplayHandle {
                    id: output_name.clone(),
                    output_name,
                    width,
                    height,
                    offset_x: right_edge,
                    offset_y: 0,
                    backend_name: self.name().into(),
                })
            }
            Ok(out) => {
                let err = String::from_utf8_lossy(&out.stderr);
                Err(anyhow!("kscreen-doctor could not attach virtual output: {err}"))
            }
            Err(e) => Err(anyhow!("kscreen-doctor invocation failed: {e}")),
        }
    }

    fn destroy_virtual_display(&mut self, handle: &VirtualDisplayHandle) -> Result<()> {
        let _ = Command::new("kscreen-doctor")
            .arg(format!("output.{}.disable", handle.output_name))
            .output();
        Ok(())
    }
}

/// X11 RandR virtual output adapter (uses an unused VIRTUAL/disconnected output if present).
pub struct X11VirtualDisplayBackend {
    created_mode: Option<String>,
}

impl X11VirtualDisplayBackend {
    pub fn new() -> Self {
        Self { created_mode: None }
    }
}

impl Default for X11VirtualDisplayBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl VirtualDisplayBackend for X11VirtualDisplayBackend {
    fn name(&self) -> &'static str {
        "X11 RandR Virtual Output"
    }

    fn is_supported(&self) -> bool {
        if std::env::var("DISPLAY").is_err() || std::env::var("WAYLAND_DISPLAY").is_ok() {
            return false;
        }
        if let Ok(out) = Command::new("xrandr").arg("--query").output() {
            let text = String::from_utf8_lossy(&out.stdout);
            return text.lines().any(|l| l.starts_with("VIRTUAL") && l.contains("disconnected"));
        }
        false
    }

    fn create_virtual_display(
        &mut self,
        width: u32,
        height: u32,
        refresh_hz: u32,
    ) -> Result<VirtualDisplayHandle> {
        let out = Command::new("xrandr").arg("--query").output()?;
        let text = String::from_utf8_lossy(&out.stdout);
        let virtual_out = text
            .lines()
            .find(|l| l.starts_with("VIRTUAL") && l.contains("disconnected"))
            .and_then(|l| l.split_whitespace().next())
            .ok_or_else(|| anyhow!("No VIRTUAL X11 output available"))?
            .to_string();

        let primary = list_displays()
            .into_iter()
            .find(|d| d.primary)
            .unwrap_or(DisplayInfo {
                id: "primary".into(),
                name: "eDP-1".into(),
                width: 1280,
                height: 800,
                refresh_hz: 60,
                x: 0,
                y: 0,
                primary: true,
                is_virtual: false,
            });

        let mode_name = format!("DECKCAST_{width}x{height}_{refresh_hz}");
        let cvt = Command::new("cvt")
            .args([
                &width.to_string(),
                &height.to_string(),
                &refresh_hz.to_string(),
            ])
            .output()?;
        let cvt_text = String::from_utf8_lossy(&cvt.stdout);
        let modeline_args: Vec<String> = cvt_text
            .lines()
            .find(|l| l.trim_start().starts_with("Modeline"))
            .map(|l| {
                l.split_whitespace()
                    .skip(2)
                    .map(|s| s.to_string())
                    .collect()
            })
            .ok_or_else(|| anyhow!("cvt failed to compute modeline"))?;

        let mut newmode = vec!["--newmode".to_string(), mode_name.clone()];
        newmode.extend(modeline_args);
        let _ = Command::new("xrandr").args(&newmode).output();
        let _ = Command::new("xrandr")
            .args(["--addmode", &virtual_out, &mode_name])
            .output();
        let enable = Command::new("xrandr")
            .args([
                "--output",
                &virtual_out,
                "--mode",
                &mode_name,
                "--right-of",
                &primary.name,
            ])
            .output()?;
        if !enable.status.success() {
            return Err(anyhow!(
                "xrandr failed to activate {virtual_out}: {}",
                String::from_utf8_lossy(&enable.stderr)
            ));
        }
        self.created_mode = Some(mode_name);
        Ok(VirtualDisplayHandle {
            id: virtual_out.clone(),
            output_name: virtual_out,
            width,
            height,
            offset_x: primary.x + primary.width as i32,
            offset_y: primary.y,
            backend_name: self.name().into(),
        })
    }

    fn destroy_virtual_display(&mut self, handle: &VirtualDisplayHandle) -> Result<()> {
        let _ = Command::new("xrandr")
            .args(["--output", &handle.output_name, "--off"])
            .output();
        if let Some(mode) = self.created_mode.take() {
            let _ = Command::new("xrandr")
                .args(["--delmode", &handle.output_name, &mode])
                .output();
            let _ = Command::new("xrandr").args(["--rmmode", &mode]).output();
        }
        Ok(())
    }
}

pub struct FallbackVirtualDisplayBackend;

impl VirtualDisplayBackend for FallbackVirtualDisplayBackend {
    fn name(&self) -> &'static str {
        "Mirror Fallback (Session lacks virtual outputs)"
    }

    fn is_supported(&self) -> bool {
        false
    }

    fn create_virtual_display(
        &mut self,
        _width: u32,
        _height: u32,
        _refresh_hz: u32,
    ) -> Result<VirtualDisplayHandle> {
        Err(anyhow!(
            "Virtual outputs are not natively supported in this compositor session"
        ))
    }

    fn destroy_virtual_display(&mut self, _handle: &VirtualDisplayHandle) -> Result<()> {
        Ok(())
    }
}

pub struct DisplayManager {
    backend: Box<dyn VirtualDisplayBackend>,
    active_virtual: Option<VirtualDisplayHandle>,
}

impl DisplayManager {
    pub fn supports_virtual_display(&self) -> bool {
        self.backend.is_supported()
    }

    pub fn backend_name(&self) -> &'static str {
        self.backend.name()
    }

    pub fn prepare_extended_display(
        &mut self,
        width: u32,
        height: u32,
        refresh_hz: u32,
    ) -> ExtendedDisplayOutcome {
        self.teardown_virtual_display();

        if !self.backend.is_supported() {
            let reason = if std::env::var("GAMESCOPE_WAYLAND_DISPLAY").is_ok() {
                "SteamOS Gaming Mode (gamescope) supports a single display surface — automatically switched to Mirror Mode. Switch to SteamOS Desktop Mode (KDE Plasma) for Extended Second Display.".into()
            } else {
                "This desktop session does not expose a native virtual monitor — automatically degraded to Mirror Mode.".into()
            };
            return ExtendedDisplayOutcome::FallbackToMirror {
                display_mode: DisplayMode::Mirror,
                reason,
            };
        }

        match self.backend.create_virtual_display(width, height, refresh_hz) {
            Ok(handle) => {
                self.active_virtual = Some(handle.clone());
                ExtendedDisplayOutcome::Created(handle)
            }
            Err(e) => {
                warn!("Virtual display creation failed ({e}); degrading cleanly to Mirror Mode");
                ExtendedDisplayOutcome::FallbackToMirror {
                    display_mode: DisplayMode::Mirror,
                    reason: format!(
                        "Virtual display unavailable on this session ({e}) — streaming in Mirror Mode instead."
                    ),
                }
            }
        }
    }

    pub fn teardown_virtual_display(&mut self) {
        if let Some(handle) = self.active_virtual.take() {
            let _ = self.backend.destroy_virtual_display(&handle);
        }
    }
}

impl Drop for DisplayManager {
    fn drop(&mut self) {
        self.teardown_virtual_display();
    }
}

pub fn create_display_manager() -> DisplayManager {
    let kde = KdeVirtualDisplayBackend;
    if kde.is_supported() {
        return DisplayManager {
            backend: Box::new(kde),
            active_virtual: None,
        };
    }
    let x11 = X11VirtualDisplayBackend::new();
    if x11.is_supported() {
        return DisplayManager {
            backend: Box::new(x11),
            active_virtual: None,
        };
    }
    DisplayManager {
        backend: Box::new(FallbackVirtualDisplayBackend),
        active_virtual: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_at_least_one_display_and_handles_graceful_fallback() {
        let displays = list_displays();
        assert!(!displays.is_empty());
        let mut mgr = DisplayManager {
            backend: Box::new(FallbackVirtualDisplayBackend),
            active_virtual: None,
        };
        match mgr.prepare_extended_display(1920, 1080, 60) {
            ExtendedDisplayOutcome::FallbackToMirror {
                display_mode,
                reason,
            } => {
                assert_eq!(display_mode, DisplayMode::Mirror);
                assert!(!reason.is_empty());
            }
            ExtendedDisplayOutcome::Created(_) => panic!("expected graceful fallback"),
        }
    }
}
