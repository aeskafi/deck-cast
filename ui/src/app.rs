use crate::diagnostics_modal::show_diagnostics_modal;
use crate::gamepad::{GamepadAction, GamepadPoller};
use crate::qr_modal::show_qr_modal;
use crate::theme::{apply_theme, badge, card_frame, recessed_frame, section_header, Palette};
use crate::viewport::{render_receiver_viewport, ViewportState};
use deckcast_app_core::{
    AppSettings, HostConfig, HostHandle, HostState, ReceiverConnectParams, ReceiverHandle,
    ReceiverState,
};
use deckcast_discovery::{
    select_best_interface, DiscoveredDevice, DiscoveryService, LocalServiceAnnouncement,
};
use deckcast_display_manager::{create_display_manager, list_displays, DisplayInfo};
use deckcast_media_engine::{
    run_system_diagnostics, AudioControlState, DiagnosticReport, DiagnosticStatus, LatestFrameSlot,
};
use deckcast_protocol::{
    generate_pin, AppMode, ConnectionUri, DisplayMode, QualityPreset, StreamStats, VideoCodec,
};
use egui::{Color32, RichText, ScrollArea};
use std::sync::{Arc, RwLock};
use tokio::runtime::Runtime;
use tracing::{info, warn};

pub struct DeckCastApp {
    rt: Arc<Runtime>,
    settings: AppSettings,
    diagnostics: DiagnosticReport,
    displays: Vec<DisplayInfo>,
    supports_virtual_display: bool,
    discovery: Option<DiscoveryService>,
    host_handle: Option<HostHandle>,
    receiver_handle: Option<ReceiverHandle>,
    frame_slot: LatestFrameSlot,
    audio_control: AudioControlState,
    host_stats: Arc<RwLock<StreamStats>>,
    rx_stats: Arc<RwLock<StreamStats>>,
    current_pin: String,
    manual_host_input: String,
    manual_pin_input: String,
    pending_pin_target: Option<(String, String, u16)>,
    pin_modal_input: String,
    pin_modal_error: Option<String>,
    active_connection: Option<(String, u16, Option<String>)>,
    native_screen_size: (u32, u32),
    selected_device_idx: usize,
    show_advanced: bool,
    show_diagnostics: bool,
    show_qr: bool,
    status_toast: Option<(String, bool)>,
    viewport: ViewportState,
    gamepad: GamepadPoller,
}

impl DeckCastApp {
    pub fn new(
        rt: Arc<Runtime>,
        initial_mode: Option<AppMode>,
        auto_connect: Option<String>,
        force_test_pattern: bool,
        start_fullscreen: bool,
    ) -> Self {
        let mut settings = AppSettings::load();
        if let Some(m) = initial_mode {
            settings.mode = m;
        }
        if force_test_pattern {
            settings.stream_config.use_test_pattern = true;
        }

        let diagnostics = run_system_diagnostics();
        let displays = list_displays();
        let native_screen_size = displays
            .iter()
            .find(|d| d.primary)
            .or_else(|| displays.first())
            .map(|d| ((d.width & !1).max(640), (d.height & !1).max(480)))
            .unwrap_or((1920, 1080));
        let supports_virtual_display = create_display_manager().supports_virtual_display();
        let discovery = DiscoveryService::start(settings.device_id.clone()).ok();

        let audio_control = AudioControlState::default();
        audio_control.set_muted(settings.audio_muted);
        audio_control.set_volume(settings.audio_volume);

        let viewport = ViewportState {
            is_fullscreen: start_fullscreen,
            scaling_mode: settings.scaling_mode,
            show_hud: settings.show_hud,
            audio_muted: settings.audio_muted,
            audio_volume: settings.audio_volume,
            input_forwarding: settings.stream_config.input_forwarding_enabled,
            ..ViewportState::default()
        };

        let mut app = Self {
            rt,
            current_pin: generate_pin(),
            manual_host_input: settings.last_manual_host.clone(),
            manual_pin_input: String::new(),
            pending_pin_target: None,
            pin_modal_input: String::new(),
            pin_modal_error: None,
            active_connection: None,
            native_screen_size,
            settings,
            diagnostics,
            displays,
            supports_virtual_display,
            discovery,
            host_handle: None,
            receiver_handle: None,
            frame_slot: LatestFrameSlot::new(),
            audio_control,
            host_stats: Arc::new(RwLock::new(StreamStats::default())),
            rx_stats: Arc::new(RwLock::new(StreamStats::default())),
            selected_device_idx: 0,
            show_advanced: false,
            show_diagnostics: false,
            show_qr: false,
            status_toast: None,
            viewport,
            gamepad: GamepadPoller::new(),
        };

        if let Some(target) = auto_connect {
            app.settings.mode = AppMode::Receiver;
            app.manual_host_input = target;
            app.connect_manual(&[]);
        }

        app
    }

    fn start_host(&mut self) {
        self.stop_host();
        let pin = if self.settings.pin_required {
            Some(self.current_pin.clone())
        } else {
            None
        };
        let cfg = HostConfig {
            device_id: self.settings.device_id.clone(),
            device_name: self.settings.device_name.clone(),
            bind_port: self.settings.control_port,
            pin: pin.clone(),
            allow_remote_input: self.settings.stream_config.input_forwarding_enabled,
            force_test_pattern: self.settings.stream_config.use_test_pattern,
        };
        let diag = self.diagnostics.clone();
        let stats = Arc::clone(&self.host_stats);
        match self.rt.block_on(HostHandle::start(cfg, diag, stats)) {
            Ok(handle) => {
                let port = handle.bound_port;
                if let Some(disc) = &self.discovery {
                    let _ = disc.announce(&LocalServiceAnnouncement {
                        device_id: self.settings.device_id.clone(),
                        device_name: self.settings.device_name.clone(),
                        os_label: self.diagnostics.os_name.clone(),
                        mode: AppMode::Host,
                        control_port: port,
                        hw_encoder: self.diagnostics.best_hw_encoder_label(),
                        pin_required: pin.is_some(),
                    });
                }
                self.host_handle = Some(handle);
                self.status_toast = Some((
                    format!("Host active on port {port} — discoverable on local network"),
                    false,
                ));
                info!("UI started Host on port {port}");
            }
            Err(e) => {
                warn!("Host failed to start: {e:#}");
                self.status_toast = Some((format!("Failed to start Host: {e:#}"), true));
            }
        }
    }

    fn stop_host(&mut self) {
        if let Some(mut h) = self.host_handle.take() {
            h.stop();
        }
        if let Some(disc) = &self.discovery {
            disc.unannounce();
        }
    }

    fn connect_to_host(&mut self, host: String, port: u16, pin: Option<String>) -> bool {
        self.disconnect_receiver();
        self.frame_slot.clear();
        self.viewport.texture = None;
        self.settings.last_manual_host = format!("{host}:{port}");
        let _ = self.settings.save();

        let pin_saved = pin.clone();
        let params = ReceiverConnectParams {
            device_id: self.settings.device_id.clone(),
            device_name: self.settings.device_name.clone(),
            host: host.clone(),
            port,
            pin,
            stream_config: self.settings.stream_config.clone(),
            headless_audio: false,
        };
        let diag = self.diagnostics.clone();
        let slot = self.frame_slot.clone();
        let stats = Arc::clone(&self.rx_stats);
        let audio = self.audio_control.clone();

        match self
            .rt
            .block_on(ReceiverHandle::connect(params, diag, slot, stats, audio))
        {
            Ok(handle) => {
                self.receiver_handle = Some(handle);
                self.active_connection = Some((host, port, pin_saved));
                self.viewport.video_size = (
                    self.settings.stream_config.width,
                    self.settings.stream_config.height,
                );
                self.status_toast = None;
                self.pending_pin_target = None;
                self.pin_modal_error = None;
                true
            }
            Err(e) => {
                let msg = format!("Connection failed ({host}:{port}): {e:#}");
                self.status_toast = Some((msg.clone(), true));
                if self.pending_pin_target.is_some() {
                    self.pin_modal_error = Some(msg);
                }
                false
            }
        }
    }

    fn connect_manual(&mut self, discovered: &[DiscoveredDevice]) {
        let raw = self.manual_host_input.trim().to_string();
        if raw.is_empty() {
            // If user left Host IP blank but typed a PIN while a discovered host is online, connect to it!
            if let Some(dev) = discovered.get(self.selected_device_idx).or_else(|| discovered.first()) {
                let pin = if self.manual_pin_input.trim().is_empty() {
                    None
                } else {
                    Some(self.manual_pin_input.trim().to_string())
                };
                if dev.pin_required && pin.is_none() {
                    self.pending_pin_target = Some((dev.device_name.clone(), dev.ip.to_string(), dev.port));
                    self.pin_modal_input.clear();
                    self.pin_modal_error = None;
                } else {
                    self.connect_to_host(dev.ip.to_string(), dev.port, pin);
                }
                return;
            }
            self.status_toast = Some(("Enter a Host IP address or deckcast:// URI".into(), true));
            return;
        }
        if raw.starts_with("deckcast://") {
            match ConnectionUri::parse(&raw) {
                Ok(uri) => {
                    let pin = uri.pin.or_else(|| {
                        let p = self.manual_pin_input.trim();
                        if p.is_empty() { None } else { Some(p.to_string()) }
                    });
                    self.connect_to_host(uri.host, uri.port, pin);
                }
                Err(e) => {
                    self.status_toast = Some((format!("Invalid DeckCast URI: {e}"), true));
                }
            }
            return;
        }

        let (host, port) = if let Some((h, p)) = raw.rsplit_once(':') {
            (h.to_string(), p.parse::<u16>().unwrap_or(self.settings.control_port))
        } else {
            (raw, self.settings.control_port)
        };
        let pin = if self.manual_pin_input.trim().is_empty() {
            None
        } else {
            Some(self.manual_pin_input.trim().to_string())
        };
        self.connect_to_host(host, port, pin);
    }

    fn disconnect_receiver(&mut self) {
        if let Some(mut rx) = self.receiver_handle.take() {
            rx.disconnect();
        }
        self.active_connection = None;
        self.frame_slot.clear();
        self.viewport.texture = None;
    }

    fn host_connection_uri(&self) -> ConnectionUri {
        let best_ip = select_best_interface()
            .map(|i| i.ip.to_string())
            .unwrap_or_else(|| "127.0.0.1".into());
        let port = self
            .host_handle
            .as_ref()
            .map(|h| h.bound_port)
            .unwrap_or(self.settings.control_port);
        ConnectionUri {
            host: best_ip,
            port,
            pin: if self.settings.pin_required {
                Some(self.current_pin.clone())
            } else {
                None
            },
            name: Some(self.settings.device_name.clone()),
        }
    }

    fn handle_gamepad(&mut self, ctx: &egui::Context, discovered: &[DiscoveredDevice]) {
        let actions = self.gamepad.poll_actions();
        for act in actions {
            match act {
                GamepadAction::ToggleMode => {
                    if self.receiver_handle.is_none() {
                        self.settings.mode = match self.settings.mode {
                            AppMode::Host => AppMode::Receiver,
                            AppMode::Receiver => AppMode::Host,
                        };
                    }
                }
                GamepadAction::Up => {
                    self.selected_device_idx = self.selected_device_idx.saturating_sub(1);
                }
                GamepadAction::Down => {
                    if !discovered.is_empty() {
                        self.selected_device_idx =
                            (self.selected_device_idx + 1).min(discovered.len() - 1);
                    }
                }
                GamepadAction::Confirm => {
                    if self.settings.mode == AppMode::Host {
                        if self.host_handle.is_none() {
                            self.start_host();
                        }
                    } else if self.receiver_handle.is_none() {
                        if let Some(dev) = discovered.get(self.selected_device_idx) {
                            let pin = if self.manual_pin_input.trim().is_empty() {
                                None
                            } else {
                                Some(self.manual_pin_input.trim().to_string())
                            };
                            self.connect_to_host(dev.ip.to_string(), dev.port, pin);
                        }
                    }
                }
                GamepadAction::Back => {
                    if self.receiver_handle.is_some() {
                        self.disconnect_receiver();
                    } else if self.show_diagnostics {
                        self.show_diagnostics = false;
                    } else if self.show_qr {
                        self.show_qr = false;
                    }
                }
                GamepadAction::ToggleFullscreen => {
                    self.viewport.is_fullscreen = !self.viewport.is_fullscreen;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(
                        self.viewport.is_fullscreen,
                    ));
                }
                GamepadAction::ToggleHud => {
                    self.viewport.show_hud = !self.viewport.show_hud;
                }
                GamepadAction::Left | GamepadAction::Right => {}
            }
        }
    }
}

impl eframe::App for DeckCastApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let p = apply_theme(ctx, self.settings.dark_mode);
        let discovered = self
            .discovery
            .as_ref()
            .map(|d| d.list_devices())
            .unwrap_or_default();

        self.handle_gamepad(ctx, &discovered);

        // If Receiver is actively streaming, show the dedicated low-latency full-window video viewport!
        if let Some(rx_state) = self.receiver_handle.as_ref().map(|r| r.current_state()) {
            if matches!(rx_state, ReceiverState::Streaming { .. }) {
                let stats_snapshot = self
                    .rx_stats
                    .read()
                    .map(|s| s.clone())
                    .unwrap_or_default();
                let vp_actions = render_receiver_viewport(
                    ctx,
                    &mut self.viewport,
                    &self.frame_slot,
                    &stats_snapshot,
                    &rx_state,
                    self.receiver_handle.as_ref(),
                    self.native_screen_size,
                    p,
                );
                if let Some((new_w, new_h)) = vp_actions.resolution_change {
                    self.settings.stream_config.width = (new_w & !1).max(320);
                    self.settings.stream_config.height = (new_h & !1).max(240);
                    let _ = self.settings.save();
                    if let Some((host, port, pin)) = self.active_connection.clone() {
                        self.connect_to_host(host, port, pin);
                    }
                }
                if vp_actions.toggle_fullscreen {
                    self.viewport.is_fullscreen = !self.viewport.is_fullscreen;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(
                        self.viewport.is_fullscreen,
                    ));
                }
                if vp_actions.audio_changed {
                    self.settings.audio_muted = self.viewport.audio_muted;
                    self.settings.audio_volume = self.viewport.audio_volume;
                    if let Some(rx) = &self.receiver_handle {
                        rx.set_audio(self.viewport.audio_muted, self.viewport.audio_volume);
                    }
                }
                if vp_actions.disconnect_requested {
                    if self.viewport.is_fullscreen {
                        self.viewport.is_fullscreen = false;
                        ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
                    }
                    self.disconnect_receiver();
                }
                return;
            }
        }

        // Top Header Bar (responsive wrapping on narrower windows)
        egui::TopBottomPanel::top("deckcast_header")
            .frame(
                egui::Frame::none()
                    .fill(p.surface)
                    .stroke(egui::Stroke::new(1.0, p.border_subtle))
                    .inner_margin(egui::Margin::symmetric(18.0, 11.0)),
            )
            .show(ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("●").color(p.accent).size(18.0));
                    ui.label(RichText::new("DeckCast").strong().size(19.0).color(p.text_primary));
                    badge(ui, concat!("v", env!("CARGO_PKG_VERSION")), p.accent);
                    ui.add_space(12.0);

                    // Segmented Unified Mode Switcher
                    egui::Frame::none()
                        .fill(p.surface_recessed)
                        .stroke(egui::Stroke::new(1.0, p.border_subtle))
                        .rounding(egui::Rounding::same(10.0))
                        .inner_margin(egui::Margin::same(3.0))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 4.0;
                                let host_active = self.settings.mode == AppMode::Host;
                                let host_btn = egui::Button::new(
                                    RichText::new("Share Screen (Host)")
                                        .color(if host_active { Color32::WHITE } else { p.text_muted })
                                        .strong(),
                                )
                                .rounding(egui::Rounding::same(7.0))
                                .stroke(egui::Stroke::NONE)
                                .fill(if host_active { p.accent } else { Color32::TRANSPARENT });
                                if ui.add(host_btn).clicked() {
                                    self.settings.mode = AppMode::Host;
                                    let _ = self.settings.save();
                                }

                                let rx_active = self.settings.mode == AppMode::Receiver;
                                let rx_btn = egui::Button::new(
                                    RichText::new("Use as Display (Receiver)")
                                        .color(if rx_active { Color32::WHITE } else { p.text_muted })
                                        .strong(),
                                )
                                .rounding(egui::Rounding::same(7.0))
                                .stroke(egui::Stroke::NONE)
                                .fill(if rx_active { p.accent } else { Color32::TRANSPARENT });
                                if ui.add(rx_btn).clicked() {
                                    self.settings.mode = AppMode::Receiver;
                                    let _ = self.settings.save();
                                }
                            });
                        });

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let theme_lbl = if self.settings.dark_mode {
                            "Light Theme"
                        } else {
                            "Dark Theme"
                        };
                        if ui.button(theme_lbl).clicked() {
                            self.settings.dark_mode = !self.settings.dark_mode;
                            let _ = self.settings.save();
                        }
                        if ui.button("Diagnostics").clicked() {
                            self.show_diagnostics = true;
                        }
                        if self.gamepad.is_connected() {
                            badge(ui, "Gamepad Ready", p.ok);
                        }
                    });
                });
            });

        // Bottom Smart Diagnostics Status Bar (responsive)
        egui::TopBottomPanel::bottom("deckcast_statusbar")
            .frame(
                egui::Frame::none()
                    .fill(p.surface)
                    .stroke(egui::Stroke::new(1.0, p.border_subtle))
                    .inner_margin(egui::Margin::symmetric(18.0, 8.0)),
            )
            .show(ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    let hw_ok = !self.diagnostics.working_hw_encoders.is_empty();
                    badge(
                        ui,
                        &self.diagnostics.best_hw_encoder_label(),
                        if hw_ok { p.ok } else { p.warn },
                    );
                    let cap_color = if self.diagnostics.pipewire_active {
                        p.ok
                    } else {
                        p.warn
                    };
                    badge(
                        ui,
                        if self.diagnostics.pipewire_active {
                            "PipeWire Active"
                        } else {
                            &self.diagnostics.session_type
                        },
                        cap_color,
                    );
                    if let Some(best_if) = select_best_interface() {
                        let lbl = match best_if.speed_mbps {
                            Some(s) => format!("{} • {} ({} Mbps)", best_if.kind.label(), best_if.ip, s),
                            None => format!("{} • {}", best_if.kind.label(), best_if.ip),
                        };
                        badge(ui, &lbl, p.accent);
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("Full Diagnostics").clicked() {
                            self.show_diagnostics = true;
                        }
                        let warns = self
                            .diagnostics
                            .checks
                            .iter()
                            .filter(|c| c.status != DiagnosticStatus::Ok)
                            .count();
                        if warns > 0 {
                            ui.label(
                                RichText::new(format!("{warns} notice(s)"))
                                    .small()
                                    .color(p.warn),
                            );
                        }
                    });
                });
            });

        // Main Responsive Workspace
        egui::CentralPanel::default()
            .frame(
                egui::Frame::none()
                    .fill(p.bg)
                    .inner_margin(egui::Margin::symmetric(18.0, 14.0)),
            )
            .show(ctx, |ui| {
                let mut dismiss_toast = false;
                if let Some((msg, is_err)) = &self.status_toast {
                    let col = if *is_err { p.danger } else { p.ok };
                    egui::Frame::none()
                        .fill(Color32::from_rgba_unmultiplied(col.r(), col.g(), col.b(), 26))
                        .stroke(egui::Stroke::new(1.0, col))
                        .rounding(egui::Rounding::same(10.0))
                        .inner_margin(egui::Margin::symmetric(14.0, 9.0))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(msg).color(col).strong());
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    if ui.small_button("×").clicked() {
                                        dismiss_toast = true;
                                    }
                                });
                            });
                        });
                    ui.add_space(10.0);
                }
                if dismiss_toast {
                    self.status_toast = None;
                }

                ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    // Cap ultra-wide content cleanly while filling Steam Deck 1280x800 naturally
                    let max_w = ui.available_width().min(1360.0);
                    ui.set_max_width(max_w);
                    match self.settings.mode {
                        AppMode::Host => self.render_host_view(ui, p),
                        AppMode::Receiver => self.render_receiver_view(ui, &discovered, p),
                    }
                });
            });

        // Modals
        let diag_act =
            show_diagnostics_modal(ctx, &mut self.show_diagnostics, &self.diagnostics, p);
        if diag_act.rerun_requested {
            self.diagnostics = run_system_diagnostics();
            self.displays = list_displays();
            self.supports_virtual_display = create_display_manager().supports_virtual_display();
        }

        let uri = self.host_connection_uri();
        show_qr_modal(ctx, &mut self.show_qr, &uri, p);
        self.render_pin_prompt_modal(ctx, p);

        // Keep mDNS device list & Host telemetry smoothly refreshed
        ctx.request_repaint_after(std::time::Duration::from_millis(500));
    }
}

impl DeckCastApp {
    fn render_host_view(&mut self, ui: &mut egui::Ui, p: Palette) {
        if ui.available_width() >= 860.0 {
            ui.columns(2, |cols| {
                cols[0].vertical(|ui| self.render_host_primary(ui, p));
                cols[1].vertical(|ui| self.render_host_secondary(ui, p));
            });
        } else {
            self.render_host_primary(ui, p);
            ui.add_space(12.0);
            self.render_host_secondary(ui, p);
        }
    }

    fn render_host_primary(&mut self, ui: &mut egui::Ui, p: Palette) {
        card_frame(p).show(ui, |ui| {
            section_header(
                ui,
                "Share This Screen (Host)",
                Some("Advertise over mDNS so any DeckCast Receiver can connect in one click."),
                p,
            );
            ui.add_space(6.0);

            let state = self
                .host_handle
                .as_ref()
                .map(|h| h.current_state())
                .unwrap_or(HostState::Idle);

            match &state {
                HostState::Idle => {
                    let start_btn = egui::Button::new(
                        RichText::new("Start Sharing Screen")
                            .size(15.5)
                            .color(Color32::WHITE)
                            .strong(),
                    )
                    .min_size(egui::vec2(ui.available_width().min(260.0), 44.0))
                    .fill(p.accent);
                    if ui.add(start_btn).clicked() {
                        self.start_host();
                    }
                }
                HostState::Listening { port } => {
                    recessed_frame(p).show(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            badge(ui, "LISTENING", p.ok);
                            ui.label(
                                RichText::new(format!("Waiting for Receiver on TCP :{port}"))
                                    .color(p.text_primary),
                            );
                        });
                    });
                    ui.add_space(10.0);
                    let stop_btn = egui::Button::new(
                        RichText::new("Stop Sharing").color(Color32::WHITE).strong(),
                    )
                    .min_size(egui::vec2(150.0, 38.0))
                    .fill(p.danger);
                    if ui.add(stop_btn).clicked() {
                        self.stop_host();
                    }
                }
                HostState::Streaming {
                    peer_name,
                    peer_ip,
                    encoder_name,
                    hw_accelerated,
                    display_mode,
                    fallback_notice,
                } => {
                    recessed_frame(p).show(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            badge(ui, "LIVE STREAMING", p.ok);
                            ui.label(
                                RichText::new(format!("Connected to {peer_name} ({peer_ip})"))
                                    .strong(),
                            );
                        });
                        ui.add_space(6.0);
                        if let Ok(st) = self.host_stats.read() {
                            ui.horizontal_wrapped(|ui| {
                                badge(ui, &format!("{:.1} FPS", st.fps), p.ok);
                                badge(ui, &format!("{:.1} Mbps", st.bitrate_mbps), p.accent);
                                badge(
                                    ui,
                                    encoder_name,
                                    if *hw_accelerated { p.ok } else { p.warn },
                                );
                                badge(
                                    ui,
                                    match display_mode {
                                        DisplayMode::Mirror => "Mirror",
                                        DisplayMode::Extend => "Extended",
                                    },
                                    p.accent,
                                );
                            });
                        }
                    });
                    if let Some(notice) = fallback_notice {
                        ui.add_space(6.0);
                        ui.label(RichText::new(notice).color(p.warn).size(12.5));
                    }
                    ui.add_space(10.0);
                    let stop_btn = egui::Button::new(
                        RichText::new("Disconnect & Stop").color(Color32::WHITE).strong(),
                    )
                    .min_size(egui::vec2(170.0, 38.0))
                    .fill(p.danger);
                    if ui.add(stop_btn).clicked() {
                        self.stop_host();
                    }
                }
                HostState::Error(err) => {
                    ui.label(RichText::new(err).color(p.danger));
                    if ui.button("Retry").clicked() {
                        self.start_host();
                    }
                }
            }
        });

        ui.add_space(12.0);

        // Pairing PIN & QR Code Card
        card_frame(p).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Pairing & Security").strong().size(16.5));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("Show QR Code").clicked() {
                        self.show_qr = true;
                    }
                });
            });
            ui.add_space(6.0);
            if ui
                .checkbox(
                    &mut self.settings.pin_required,
                    "Require 6-digit Pairing PIN (recommended)",
                )
                .changed()
            {
                let _ = self.settings.save();
                if self.host_handle.is_some() {
                    self.start_host();
                }
            }

            if self.settings.pin_required {
                ui.add_space(8.0);
                let formatted_pin = if self.current_pin.len() == 6 {
                    format!("{}  {}", &self.current_pin[..3], &self.current_pin[3..])
                } else {
                    self.current_pin.clone()
                };
                recessed_frame(p).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(formatted_pin)
                                .monospace()
                                .size(30.0)
                                .strong()
                                .color(p.accent),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.button("New PIN").clicked() {
                                self.current_pin = generate_pin();
                                if self.host_handle.is_some() {
                                    self.start_host();
                                }
                            }
                        });
                    });
                });
            }
            ui.add_space(8.0);
            let uri = self.host_connection_uri();
            ui.label(
                RichText::new(format!("Manual Connect: {}:{}", uri.host, uri.port))
                    .monospace()
                    .size(12.5)
                    .color(p.text_muted),
            );
        });
    }

    fn render_host_secondary(&mut self, ui: &mut egui::Ui, p: Palette) {
        card_frame(p).show(ui, |ui| {
            section_header(ui, "Host Options", None, p);

            ui.horizontal(|ui| {
                ui.label("Device Name:");
                let w = (ui.available_width() - 8.0).max(140.0);
                if ui
                    .add(
                        egui::TextEdit::singleline(&mut self.settings.device_name)
                            .desired_width(w),
                    )
                    .changed()
                {
                    let _ = self.settings.save();
                }
            });
            ui.add_space(6.0);

            ui.checkbox(
                &mut self.settings.stream_config.input_forwarding_enabled,
                "Allow Receiver to control Host mouse & keyboard",
            );
            if !self.diagnostics.uinput_writable {
                ui.label(
                    RichText::new("Tip: Open Diagnostics for /dev/uinput setup instructions.")
                        .small()
                        .color(p.warn),
                );
            }
            ui.add_space(2.0);
            if ui
                .checkbox(
                    &mut self.settings.stream_config.use_test_pattern,
                    "Use Synthetic Test Pattern (for latency/network testing)",
                )
                .changed()
                && self.host_handle.is_some()
            {
                self.start_host();
            }
        });

        ui.add_space(12.0);

        card_frame(p).show(ui, |ui| {
            section_header(ui, "Detected Host Displays", None, p);
            for d in &self.displays {
                recessed_frame(p).show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        badge(
                            ui,
                            if d.primary { "PRIMARY" } else { "DISPLAY" },
                            if d.primary { p.accent } else { p.text_muted },
                        );
                        ui.label(RichText::new(&d.name).strong());
                        ui.label(
                            RichText::new(format!(
                                "{}×{} @ {}Hz (+{},+{})",
                                d.width, d.height, d.refresh_hz, d.x, d.y
                            ))
                            .monospace()
                            .size(12.5)
                            .color(p.text_muted),
                        );
                    });
                });
                ui.add_space(4.0);
            }
            ui.add_space(4.0);
            if self.supports_virtual_display {
                badge(ui, "Extended Virtual Display Supported", p.ok);
            } else {
                ui.label(
                    RichText::new(
                        "Note: Extended Virtual Display gracefully degrades to Mirror Mode in this compositor session.",
                    )
                    .small()
                    .color(p.warn),
                );
            }
        });
    }

    fn render_receiver_view(
        &mut self,
        ui: &mut egui::Ui,
        discovered: &[DiscoveredDevice],
        p: Palette,
    ) {
        if ui.available_width() >= 860.0 {
            ui.columns(2, |cols| {
                cols[0].vertical(|ui| self.render_receiver_devices(ui, discovered, p));
                cols[1].vertical(|ui| self.render_receiver_presets(ui, p));
            });
        } else {
            self.render_receiver_devices(ui, discovered, p);
            ui.add_space(12.0);
            self.render_receiver_presets(ui, p);
        }
    }

    fn render_receiver_devices(
        &mut self,
        ui: &mut egui::Ui,
        discovered: &[DiscoveredDevice],
        p: Palette,
    ) {
        card_frame(p).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Discovered Hosts").strong().size(16.5));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    badge(
                        ui,
                        &format!("{} online", discovered.len()),
                        if discovered.is_empty() { p.text_muted } else { p.ok },
                    );
                });
            });
            ui.label(
                RichText::new("Zero-config mDNS discovery (_deckcast._tcp.local.)")
                    .size(12.5)
                    .color(p.text_muted),
            );
            ui.add_space(8.0);

            if discovered.is_empty() {
                recessed_frame(p).show(ui, |ui| {
                    ui.label(
                        RichText::new(
                            "Scanning local network...\nStart DeckCast in Host mode on your Steam Deck or laptop, or enter an IP below.",
                        )
                        .color(p.text_muted),
                    );
                });
            } else {
                let mut connect_req: Option<(String, String, u16, bool)> = None;
                for (idx, dev) in discovered.iter().enumerate() {
                    let is_sel = idx == self.selected_device_idx;
                    egui::Frame::none()
                        .fill(if is_sel {
                            p.surface_elevated
                        } else {
                            p.surface_recessed
                        })
                        .stroke(egui::Stroke::new(
                            if is_sel { 1.5 } else { 1.0 },
                            if is_sel { p.accent } else { p.border_subtle },
                        ))
                        .rounding(egui::Rounding::same(10.0))
                        .inner_margin(egui::Margin::same(12.0))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.vertical(|ui| {
                                    ui.horizontal_wrapped(|ui| {
                                        ui.label(RichText::new(&dev.device_name).strong().size(15.5));
                                        badge(ui, dev.interface_kind.label(), p.ok);
                                        if dev.pin_required {
                                            badge(ui, "PIN", p.warn);
                                        }
                                    });
                                    ui.label(
                                        RichText::new(format!(
                                            "{}:{} • {} • {}",
                                            dev.ip, dev.port, dev.os_label, dev.hw_encoder
                                        ))
                                        .small()
                                        .color(p.text_muted),
                                    );
                                });
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        let btn = egui::Button::new(
                                            RichText::new("Connect").color(Color32::WHITE).strong(),
                                        )
                                        .min_size(egui::vec2(92.0, 34.0))
                                        .fill(p.accent);
                                        if ui.add(btn).clicked() {
                                            self.selected_device_idx = idx;
                                            connect_req = Some((
                                                dev.device_name.clone(),
                                                dev.ip.to_string(),
                                                dev.port,
                                                dev.pin_required,
                                            ));
                                        }
                                    },
                                );
                            });
                        });
                    ui.add_space(6.0);
                }
                if let Some((name, ip, port, pin_required)) = connect_req {
                    if pin_required && self.manual_pin_input.trim().is_empty() {
                        self.pending_pin_target = Some((name, ip, port));
                        self.pin_modal_input.clear();
                        self.pin_modal_error = None;
                    } else {
                        let pin = if self.manual_pin_input.trim().is_empty() {
                            None
                        } else {
                            Some(self.manual_pin_input.trim().to_string())
                        };
                        self.connect_to_host(ip, port, pin);
                    }
                }
            }
        });

        ui.add_space(12.0);

        // Manual IP / Port / Pairing URI
        card_frame(p).show(ui, |ui| {
            section_header(
                ui,
                "Manual Connect",
                Some("Direct IP:port or paste a deckcast:// QR URI (optional if listed above)."),
                p,
            );
            let field_w = (ui.available_width() - 108.0).max(140.0);
            ui.horizontal(|ui| {
                ui.add_sized([96.0, 24.0], egui::Label::new("Host IP / URI:"));
                ui.add(
                    egui::TextEdit::singleline(&mut self.manual_host_input)
                        .hint_text("192.168.1.42:54717 or deckcast://...")
                        .desired_width(field_w),
                );
            });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.add_sized([96.0, 24.0], egui::Label::new("6-Digit PIN:"));
                let pin_w = (field_w - 104.0).max(100.0);
                ui.add(
                    egui::TextEdit::singleline(&mut self.manual_pin_input)
                        .hint_text("Optional")
                        .desired_width(pin_w),
                );
                let btn = egui::Button::new(
                    RichText::new("Connect").color(Color32::WHITE).strong(),
                )
                .min_size(egui::vec2(92.0, 30.0))
                .fill(p.accent);
                if ui.add(btn).clicked() {
                    self.connect_manual(discovered);
                }
            });
        });
    }

    fn render_receiver_presets(&mut self, ui: &mut egui::Ui, p: Palette) {
        card_frame(p).show(ui, |ui| {
            section_header(ui, "Display & Stream Quality", None, p);

            // Display Mode segmented pills
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Display Mode:").strong());
                for (mode, lbl) in [
                    (DisplayMode::Mirror, "Mirror Screen"),
                    (DisplayMode::Extend, "Extended Second Display"),
                ] {
                    let active = self.settings.stream_config.display_mode == mode;
                    let btn = egui::Button::new(
                        RichText::new(lbl).color(if active { Color32::WHITE } else { p.text_muted }),
                    )
                    .fill(if active { p.accent } else { p.surface_elevated });
                    if ui.add(btn).clicked() {
                        self.settings.stream_config.display_mode = mode;
                        let _ = self.settings.save();
                    }
                }
            });

            ui.add_space(10.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Resolution:").strong());
                let (nw, nh) = self.native_screen_size;
                let is_native = self.settings.stream_config.width == nw
                    && self.settings.stream_config.height == nh;
                let fit_btn = egui::Button::new(
                    RichText::new(format!("Match This Screen ({nw}×{nh})"))
                        .color(if is_native { Color32::WHITE } else { p.text_primary })
                        .strong(),
                )
                .fill(if is_native { p.ok } else { p.surface_elevated });
                if ui.add(fit_btn).clicked() {
                    self.settings.stream_config.width = nw;
                    self.settings.stream_config.height = nh;
                    let _ = self.settings.save();
                }
                for (w, h, lbl) in [
                    (1280, 800, "1280×800"),
                    (1920, 1080, "1080p"),
                    (1920, 1200, "1200p"),
                    (1280, 720, "720p"),
                ] {
                    let act = self.settings.stream_config.width == w
                        && self.settings.stream_config.height == h;
                    if ui.selectable_label(act, lbl).clicked() {
                        self.settings.stream_config.width = w;
                        self.settings.stream_config.height = h;
                        let _ = self.settings.save();
                    }
                }
            });

            ui.add_space(10.0);
            ui.label(RichText::new("Quality Preset:").strong());
            ui.add_space(4.0);
            let preset_specs = [
                (
                    QualityPreset::Gaming,
                    "Gaming — Ultra-Low Latency",
                    "60 FPS • 18 Mbps • H.264 • Fastest response",
                ),
                (
                    QualityPreset::Balanced,
                    "Balanced",
                    "60 FPS • 12 Mbps • H.264 • Smooth everyday display",
                ),
                (
                    QualityPreset::DesktopCoding,
                    "Desktop / Coding — Sharp Text",
                    "60 FPS • 28 Mbps • High bitrate for crisp UI & code",
                ),
            ];
            for (preset, title, desc) in preset_specs {
                let selected = self.settings.stream_config.preset == preset;
                let frame = egui::Frame::none()
                    .fill(if selected {
                        Color32::from_rgba_unmultiplied(p.accent.r(), p.accent.g(), p.accent.b(), 34)
                    } else {
                        p.surface_recessed
                    })
                    .stroke(egui::Stroke::new(
                        if selected { 1.5 } else { 1.0 },
                        if selected { p.accent } else { p.border_subtle },
                    ))
                    .rounding(egui::Rounding::same(10.0))
                    .inner_margin(egui::Margin::symmetric(12.0, 9.0));
                let resp = frame
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.label(
                                    RichText::new(title)
                                        .strong()
                                        .color(if selected { p.accent } else { p.text_primary }),
                                );
                                ui.label(RichText::new(desc).small().color(p.text_muted));
                            });
                            if selected {
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        badge(ui, "ACTIVE", p.accent);
                                    },
                                );
                            }
                        });
                    })
                    .response
                    .interact(egui::Sense::click());
                if resp.clicked() {
                    preset.apply_to(&mut self.settings.stream_config);
                    let _ = self.settings.save();
                }
                ui.add_space(5.0);
            }

            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                ui.checkbox(
                    &mut self.settings.stream_config.audio_enabled,
                    "Stream System Audio (Opus)",
                );
                ui.checkbox(
                    &mut self.settings.stream_config.input_forwarding_enabled,
                    "Enable Remote Mouse/KB",
                );
            });

            ui.add_space(8.0);
            let adv_lbl = if self.show_advanced {
                "▾ Hide Advanced Video Settings"
            } else {
                "▸ Advanced Video Settings"
            };
            if ui.button(adv_lbl).clicked() {
                self.show_advanced = !self.show_advanced;
            }

            if self.show_advanced {
                ui.add_space(6.0);
                recessed_frame(p).show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label("Custom Size:");
                        ui.add(
                            egui::DragValue::new(&mut self.settings.stream_config.width)
                                .range(640..=3840)
                                .speed(16)
                                .suffix(" px"),
                        );
                        ui.label("×");
                        ui.add(
                            egui::DragValue::new(&mut self.settings.stream_config.height)
                                .range(480..=2160)
                                .speed(16)
                                .suffix(" px"),
                        );
                    });
                    ui.horizontal_wrapped(|ui| {
                        ui.label("FPS:");
                        for fps in [30u32, 60, 90] {
                            if ui
                                .selectable_label(
                                    self.settings.stream_config.fps == fps,
                                    format!("{fps}"),
                                )
                                .clicked()
                            {
                                self.settings.stream_config.fps = fps;
                                self.settings.stream_config.preset = QualityPreset::Custom;
                            }
                        }
                        ui.separator();
                        ui.label("Codec:");
                        for c in [VideoCodec::H264, VideoCodec::Hevc] {
                            if ui
                                .selectable_label(
                                    self.settings.stream_config.codec == c,
                                    c.display_name(),
                                )
                                .clicked()
                            {
                                self.settings.stream_config.codec = c;
                                self.settings.stream_config.preset = QualityPreset::Custom;
                            }
                        }
                    });
                    ui.add(
                        egui::Slider::new(
                            &mut self.settings.stream_config.bitrate_kbps,
                            2_000..=80_000,
                        )
                        .text("Bitrate (kbps)"),
                    );
                });
            }
        });
    }

    fn render_pin_prompt_modal(&mut self, ctx: &egui::Context, p: Palette) {
        let Some((host_name, host_ip, host_port)) = self.pending_pin_target.clone() else {
            return;
        };
        let mut open = true;
        let mut submit = false;
        let mut cancel = false;

        egui::Window::new(format!("Enter 6-Digit PIN — {host_name}"))
            .open(&mut open)
            .resizable(false)
            .collapsible(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.label(
                    RichText::new(format!("Connecting to {host_name} ({host_ip}:{host_port})"))
                        .color(p.text_muted),
                );
                ui.add_space(8.0);
                let resp = ui.add(
                    egui::TextEdit::singleline(&mut self.pin_modal_input)
                        .hint_text("6-digit PIN from Host")
                        .font(egui::FontId::monospace(24.0))
                        .desired_width(220.0),
                );
                resp.request_focus();
                if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    submit = true;
                }
                if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    cancel = true;
                }
                if let Some(err) = &self.pin_modal_error {
                    ui.add_space(6.0);
                    ui.label(RichText::new(err).color(p.danger).small());
                }
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    let connect_btn = egui::Button::new(
                        RichText::new("Pair & Connect").color(Color32::WHITE).strong(),
                    )
                    .fill(p.accent);
                    if ui.add(connect_btn).clicked() {
                        submit = true;
                    }
                    if ui.button("Cancel").clicked() {
                        cancel = true;
                    }
                });
            });

        if cancel || !open {
            self.pending_pin_target = None;
            self.pin_modal_error = None;
            return;
        }
        if submit {
            let pin = self.pin_modal_input.trim().to_string();
            if pin.is_empty() {
                self.pin_modal_error = Some("Please enter the 6-digit PIN shown on the Host.".into());
            } else {
                self.manual_pin_input = pin.clone();
                self.connect_to_host(host_ip, host_port, Some(pin));
            }
        }
    }
}
