use crate::theme::{badge, Palette};
use deckcast_app_core::{ReceiverHandle, ReceiverState};
use deckcast_media_engine::LatestFrameSlot;
use deckcast_protocol::{
    DisplayMode, MouseButton, RemoteInputEvent, ScalingMode, StreamStats,
};
use egui::{
    Color32, ColorImage, Key, Margin, PointerButton, Pos2, Rect, RichText, Rounding, Stroke,
    TextureHandle, TextureOptions, Vec2,
};
use std::time::{Duration, Instant};

pub struct ViewportState {
    pub texture: Option<TextureHandle>,
    pub last_frame_gen: u64,
    pub video_size: (u32, u32),
    pub is_fullscreen: bool,
    pub scaling_mode: ScalingMode,
    pub sharp_filter: bool,
    pub show_hud: bool,
    pub audio_muted: bool,
    pub audio_volume: f32,
    pub input_forwarding: bool,
    pub last_mouse_move: Instant,
    pub last_pointer_pos: Option<Pos2>,
}

impl Default for ViewportState {
    fn default() -> Self {
        Self {
            texture: None,
            last_frame_gen: 0,
            video_size: (1280, 800),
            is_fullscreen: false,
            scaling_mode: ScalingMode::Fit,
            sharp_filter: false,
            show_hud: true,
            audio_muted: false,
            audio_volume: 1.0,
            input_forwarding: false,
            last_mouse_move: Instant::now(),
            last_pointer_pos: None,
        }
    }
}

pub struct ViewportActions {
    pub disconnect_requested: bool,
    pub toggle_fullscreen: bool,
    pub audio_changed: bool,
    pub resolution_change: Option<(u32, u32)>,
}

#[allow(clippy::too_many_arguments)]
pub fn render_receiver_viewport(
    ctx: &egui::Context,
    vp: &mut ViewportState,
    frame_slot: &LatestFrameSlot,
    stats: &StreamStats,
    rx_state: &ReceiverState,
    rx_handle: Option<&ReceiverHandle>,
    native_screen_size: (u32, u32),
    p: Palette,
) -> ViewportActions {
    let mut actions = ViewportActions {
        disconnect_requested: false,
        toggle_fullscreen: false,
        audio_changed: false,
        resolution_change: None,
    };

    // Pull latest decoded frame from hardware/software decoder directly onto OpenGL texture.
    // Use NEAREST filtering in pixel-exact 1:1 or Sharp mode for razor-sharp text & pixel art.
    let tex_opts = if vp.sharp_filter || vp.scaling_mode == ScalingMode::Native1to1 {
        TextureOptions::NEAREST
    } else {
        TextureOptions::LINEAR
    };
    if let Some(frame) = frame_slot.take_if_newer(&mut vp.last_frame_gen) {
        vp.video_size = (frame.width, frame.height);
        let img = ColorImage::from_rgba_unmultiplied(
            [frame.width as usize, frame.height as usize],
            &frame.rgba,
        );
        if let Some(tex) = &mut vp.texture {
            tex.set(img, tex_opts);
        } else {
            vp.texture = Some(ctx.load_texture("deckcast_video", img, tex_opts));
        }
    }

    // Keyboard shortcuts (F11 fullscreen, H HUD, M mute, Esc exit fullscreen)
    ctx.input(|i| {
        if i.key_pressed(Key::F11) {
            actions.toggle_fullscreen = true;
        }
        if i.key_pressed(Key::Escape) && vp.is_fullscreen {
            actions.toggle_fullscreen = true;
        }
        if !vp.input_forwarding {
            if i.key_pressed(Key::H) {
                vp.show_hud = !vp.show_hud;
            }
            if i.key_pressed(Key::M) {
                vp.audio_muted = !vp.audio_muted;
                actions.audio_changed = true;
            }
        }
        if let Some(pos) = i.pointer.hover_pos() {
            if vp.last_pointer_pos.map_or(true, |prev| prev.distance(pos) > 3.0) {
                vp.last_mouse_move = Instant::now();
                vp.last_pointer_pos = Some(pos);
            }
        }
    });

    egui::CentralPanel::default()
        .frame(egui::Frame::none().fill(Color32::BLACK))
        .show(ctx, |ui| {
            let avail = ui.max_rect();
            let ppp = ctx.pixels_per_point().max(0.5);

            // Compute HiDPI-accurate scaled video rectangle (Fit / Fill / 1:1 / Stretch)
            let vid_w = vp.video_size.0.max(1) as f32;
            let vid_h = vp.video_size.1.max(1) as f32;
            let (draw_rect, uv_rect) =
                compute_video_layout(avail, vid_w, vid_h, ppp, vp.scaling_mode);

            let resp = ui.allocate_rect(avail, egui::Sense::click_and_drag());
            if resp.double_clicked() && !vp.input_forwarding {
                actions.toggle_fullscreen = true;
            }

            if let Some(tex) = &vp.texture {
                ui.painter().image(tex.id(), draw_rect, uv_rect, Color32::WHITE);
            } else {
                let host_label = match rx_state {
                    ReceiverState::Streaming {
                        host_name,
                        encoder_name,
                        decoder_name,
                        ..
                    } => format!(
                        "Connected to {host_name} ({encoder_name} -> {decoder_name})\nWaiting for first video keyframe...\n\n• If Host is on Wayland/SteamOS, approve the 'Share Screen' prompt on the Host\n• Ensure firewall allows UDP port 54718 on this Receiver\n• Or toggle 'Synthetic Test Pattern' on Host to verify network link"
                    ),
                    _ => "Waiting for first keyframe from Host...".to_string(),
                };
                ui.painter().text(
                    avail.center(),
                    egui::Align2::CENTER_CENTER,
                    host_label,
                    egui::FontId::proportional(16.0),
                    p.text_muted,
                );
            }

            // Optional Keyboard & Mouse Forwarding over the video surface
            if vp.input_forwarding {
                if let Some(handle) = rx_handle {
                    forward_viewport_input(ctx, draw_rect, handle);
                }
            }

            // Auto-hiding floating top control bar (visible on mouse move or top-edge hover)
            let pointer_near_top = vp
                .last_pointer_pos
                .is_some_and(|pos| pos.y < avail.min.y + 84.0);
            let show_toolbar =
                vp.last_mouse_move.elapsed() < Duration::from_millis(2800) || pointer_near_top;

            if show_toolbar {
                let max_bar_w = (avail.width() - 28.0).max(320.0);
                egui::Area::new(egui::Id::new("deckcast_floating_toolbar"))
                    .anchor(egui::Align2::CENTER_TOP, [0.0, 14.0])
                    .order(egui::Order::Foreground)
                    .show(ctx, |ui| {
                        ui.set_max_width(max_bar_w);
                        egui::Frame::none()
                            .fill(Color32::from_rgba_unmultiplied(13, 17, 25, 232))
                            .stroke(Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 38)))
                            .rounding(Rounding::same(14.0))
                            .inner_margin(Margin::symmetric(14.0, 8.0))
                            .show(ui, |ui| {
                                ui.horizontal_wrapped(|ui| {
                                    // Disconnect button
                                    let disc_btn = egui::Button::new(
                                        RichText::new("Disconnect").color(Color32::WHITE).strong(),
                                    )
                                    .fill(p.danger);
                                    if ui.add(disc_btn).clicked() {
                                        actions.disconnect_requested = true;
                                    }

                                    ui.separator();

                                    // Fullscreen toggle
                                    let fs_label = if vp.is_fullscreen {
                                        "Exit Fullscreen"
                                    } else {
                                        "Fullscreen (F11)"
                                    };
                                    if ui.button(fs_label).clicked() {
                                        actions.toggle_fullscreen = true;
                                    }

                                    // Scaling selector (Fit / Fill / 1:1 / Stretch) + Sharp/Smooth filter
                                    for mode in [
                                        ScalingMode::Fit,
                                        ScalingMode::Fill,
                                        ScalingMode::Native1to1,
                                        ScalingMode::Stretch,
                                    ] {
                                        let active = vp.scaling_mode == mode;
                                        let btn = egui::Button::new(
                                            RichText::new(mode.label()).color(if active {
                                                Color32::WHITE
                                            } else {
                                                p.text_muted
                                            }),
                                        )
                                        .fill(if active {
                                            p.accent
                                        } else {
                                            Color32::from_rgb(30, 35, 48)
                                        });
                                        if ui.add(btn).clicked() {
                                            vp.scaling_mode = mode;
                                        }
                                    }
                                    let filter_btn = egui::Button::new(
                                        RichText::new(if vp.sharp_filter { "Sharp" } else { "Smooth" })
                                            .color(Color32::WHITE),
                                    )
                                    .fill(if vp.sharp_filter {
                                        p.ok
                                    } else {
                                        Color32::from_rgb(30, 35, 48)
                                    });
                                    if ui
                                        .add(filter_btn)
                                        .on_hover_text("Toggle pixel-crisp Nearest vs Smooth Linear GPU scaling")
                                        .clicked()
                                    {
                                        vp.sharp_filter = !vp.sharp_filter;
                                    }

                                    ui.separator();

                                    // Live Resolution Switcher (Match Window / Match Screen / Presets)
                                    let win_phys_w = (((avail.width() * ppp) as u32) & !1).clamp(640, 3840);
                                    let win_phys_h = (((avail.height() * ppp) as u32) & !1).clamp(480, 2160);
                                    let cur_res = format!("{}×{}", vp.video_size.0, vp.video_size.1);
                                    egui::ComboBox::from_id_salt("vp_res_picker")
                                        .selected_text(RichText::new(cur_res).color(Color32::WHITE))
                                        .width(114.0)
                                        .show_ui(ui, |ui| {
                                            let win_lbl = format!("Fit Window ({win_phys_w}×{win_phys_h})");
                                            if ui
                                                .selectable_label(
                                                    vp.video_size == (win_phys_w, win_phys_h),
                                                    win_lbl,
                                                )
                                                .clicked()
                                            {
                                                actions.resolution_change = Some((win_phys_w, win_phys_h));
                                            }
                                            let (nw, nh) = native_screen_size;
                                            let fit_lbl = format!("Fit Screen ({nw}×{nh})");
                                            if ui
                                                .selectable_label(vp.video_size == (nw, nh), fit_lbl)
                                                .clicked()
                                            {
                                                actions.resolution_change = Some((nw, nh));
                                            }
                                            for (w, h, lbl) in [
                                                (1280, 800, "1280×800 (Deck Native)"),
                                                (1920, 1080, "1920×1080 (1080p)"),
                                                (1920, 1200, "1920×1200 (16:10)"),
                                                (1280, 720, "1280×720 (720p)"),
                                                (2560, 1440, "2560×1440 (1440p)"),
                                            ] {
                                                if ui
                                                    .selectable_label(vp.video_size == (w, h), lbl)
                                                    .clicked()
                                                {
                                                    actions.resolution_change = Some((w, h));
                                                }
                                            }
                                        });

                                    ui.separator();

                                    // Audio mute + volume
                                    let mute_lbl = if vp.audio_muted { "Muted" } else { "Audio" };
                                    if ui.button(mute_lbl).clicked() {
                                        vp.audio_muted = !vp.audio_muted;
                                        actions.audio_changed = true;
                                    }
                                    let vol_resp = ui.add(
                                        egui::Slider::new(&mut vp.audio_volume, 0.0..=1.5)
                                            .show_value(false)
                                            .custom_formatter(|v, _| format!("{}%", (v * 100.0) as u32)),
                                    );
                                    if vol_resp.changed() {
                                        actions.audio_changed = true;
                                    }

                                    ui.separator();

                                    // Input Forwarding toggle
                                    let inp_btn = egui::Button::new(
                                        RichText::new(if vp.input_forwarding {
                                            "Input: ON"
                                        } else {
                                            "Input: OFF"
                                        })
                                        .color(Color32::WHITE),
                                    )
                                    .fill(if vp.input_forwarding {
                                        p.ok
                                    } else {
                                        Color32::from_rgb(30, 35, 48)
                                    });
                                    if ui.add(inp_btn).clicked() {
                                        vp.input_forwarding = !vp.input_forwarding;
                                    }

                                    // Stats HUD toggle
                                    let hud_btn = egui::Button::new(
                                        RichText::new(if vp.show_hud { "HUD: ON" } else { "HUD" })
                                            .color(Color32::WHITE),
                                    )
                                    .fill(if vp.show_hud {
                                        p.accent
                                    } else {
                                        Color32::from_rgb(30, 35, 48)
                                    });
                                    if ui.add(hud_btn).clicked() {
                                        vp.show_hud = !vp.show_hud;
                                    }
                                });
                            });
                    });
            }

            // Graceful Mirror fallback notice banner (if Extend was requested on gamescope / unsupported session)
            if let ReceiverState::Streaming {
                fallback_notice: Some(notice),
                ..
            } = rx_state
            {
                egui::Area::new(egui::Id::new("deckcast_fallback_banner"))
                    .anchor(egui::Align2::CENTER_BOTTOM, [0.0, -16.0])
                    .order(egui::Order::Foreground)
                    .show(ctx, |ui| {
                        egui::Frame::none()
                            .fill(Color32::from_rgba_unmultiplied(40, 28, 8, 225))
                            .stroke(Stroke::new(1.0, p.warn))
                            .rounding(Rounding::same(10.0))
                            .inner_margin(Margin::symmetric(14.0, 8.0))
                            .show(ui, |ui| {
                                ui.label(RichText::new(notice).color(p.warn).size(13.0));
                            });
                    });
            }

            // Lightweight Real-Time Performance HUD
            if vp.show_hud {
                egui::Area::new(egui::Id::new("deckcast_perf_hud"))
                    .anchor(egui::Align2::LEFT_BOTTOM, [16.0, -16.0])
                    .order(egui::Order::Foreground)
                    .show(ctx, |ui| {
                        egui::Frame::none()
                            .fill(Color32::from_rgba_unmultiplied(12, 15, 22, 215))
                            .stroke(Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 28)))
                            .rounding(Rounding::same(10.0))
                            .inner_margin(Margin::symmetric(12.0, 8.0))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    let fps_col = if stats.fps >= 48.0 {
                                        p.ok
                                    } else if stats.fps >= 24.0 {
                                        p.warn
                                    } else {
                                        p.danger
                                    };
                                    let lat_col = if stats.e2e_latency_ms <= 25.0 {
                                        p.ok
                                    } else if stats.e2e_latency_ms <= 55.0 {
                                        p.warn
                                    } else {
                                        p.danger
                                    };
                                    ui.label(
                                        RichText::new(format!("{:.1} FPS", stats.fps))
                                            .monospace()
                                            .strong()
                                            .color(fps_col),
                                    );
                                    ui.label(RichText::new("│").color(p.border));
                                    ui.label(
                                        RichText::new(format!("{:.1} ms E2E", stats.e2e_latency_ms))
                                            .monospace()
                                            .strong()
                                            .color(lat_col),
                                    );
                                    ui.label(RichText::new("│").color(p.border));
                                    ui.label(
                                        RichText::new(format!("{:.1} ms RTT", stats.rtt_ms))
                                            .monospace()
                                            .color(p.text_muted),
                                    );
                                    ui.label(RichText::new("│").color(p.border));
                                    ui.label(
                                        RichText::new(format!("{:.1} Mbps", stats.bitrate_mbps))
                                            .monospace()
                                            .color(Color32::WHITE),
                                    );
                                });
                                ui.add_space(4.0);
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(
                                        RichText::new(format!(
                                            "{}×{}",
                                            stats.width.max(vp.video_size.0),
                                            stats.height.max(vp.video_size.1)
                                        ))
                                        .monospace()
                                        .size(12.0)
                                        .color(p.text_muted),
                                    );
                                    let codec_lbl = if stats.codec_label.is_empty() {
                                        "Initializing...".to_string()
                                    } else {
                                        stats.codec_label.clone()
                                    };
                                    badge(
                                        ui,
                                        &codec_lbl,
                                        if stats.hw_accelerated { p.ok } else { p.warn },
                                    );
                                    if stats.audio_active {
                                        badge(
                                            ui,
                                            if vp.audio_muted { "Audio Muted" } else { "Opus Audio" },
                                            if vp.audio_muted { p.warn } else { p.ok },
                                        );
                                    }
                                    if let ReceiverState::Streaming { display_mode, .. } = rx_state {
                                        let dm = match display_mode {
                                            DisplayMode::Mirror => "Mirror",
                                            DisplayMode::Extend => "Extended",
                                        };
                                        badge(ui, dm, p.accent);
                                    }
                                });
                            });
                    });
            }
        });

    ctx.request_repaint();
    actions
}

fn compute_video_layout(
    avail: Rect,
    vid_w: f32,
    vid_h: f32,
    pixels_per_point: f32,
    mode: ScalingMode,
) -> (Rect, Rect) {
    let full_uv = Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(1.0, 1.0));
    match mode {
        ScalingMode::Fit => {
            let scale = (avail.width() / vid_w).min(avail.height() / vid_h);
            let size = Vec2::new(vid_w * scale, vid_h * scale);
            (Rect::from_center_size(avail.center(), size), full_uv)
        }
        ScalingMode::Stretch => (avail, full_uv),
        ScalingMode::Native1to1 => {
            // Convert physical video pixels into exact HiDPI logical points for 1:1 physical pixel clarity
            let logical_w = vid_w / pixels_per_point;
            let logical_h = vid_h / pixels_per_point;
            let size = Vec2::new(logical_w.min(avail.width()), logical_h.min(avail.height()));
            (Rect::from_center_size(avail.center(), size), full_uv)
        }
        ScalingMode::Fill => {
            let avail_aspect = avail.width() / avail.height().max(1.0);
            let vid_aspect = vid_w / vid_h.max(1.0);
            if avail_aspect > vid_aspect {
                let keep_v = vid_aspect / avail_aspect;
                let margin = (1.0 - keep_v) * 0.5;
                (
                    avail,
                    Rect::from_min_max(Pos2::new(0.0, margin), Pos2::new(1.0, 1.0 - margin)),
                )
            } else {
                let keep_u = avail_aspect / vid_aspect;
                let margin = (1.0 - keep_u) * 0.5;
                (
                    avail,
                    Rect::from_min_max(Pos2::new(margin, 0.0), Pos2::new(1.0 - margin, 1.0)),
                )
            }
        }
    }
}

fn forward_viewport_input(ctx: &egui::Context, video_rect: Rect, rx: &ReceiverHandle) {
    ctx.input(|i| {
        if let Some(pos) = i.pointer.hover_pos() {
            if video_rect.contains(pos) && i.pointer.delta().length_sq() > 0.25 {
                let x_norm = ((pos.x - video_rect.min.x) / video_rect.width().max(1.0)).clamp(0.0, 1.0);
                let y_norm = ((pos.y - video_rect.min.y) / video_rect.height().max(1.0)).clamp(0.0, 1.0);
                rx.send_input(RemoteInputEvent::MouseMove { x_norm, y_norm });
            }
        }
        for ev in &i.events {
            match ev {
                egui::Event::PointerButton {
                    button, pressed, ..
                } => {
                    let btn = match button {
                        PointerButton::Primary => Some(MouseButton::Left),
                        PointerButton::Secondary => Some(MouseButton::Right),
                        PointerButton::Middle => Some(MouseButton::Middle),
                        _ => None,
                    };
                    if let Some(b) = btn {
                        rx.send_input(RemoteInputEvent::MouseButton {
                            button: b,
                            pressed: *pressed,
                        });
                    }
                }
                egui::Event::MouseWheel { delta, .. } => {
                    rx.send_input(RemoteInputEvent::MouseScroll {
                        dx: delta.x,
                        dy: delta.y,
                    });
                }
                egui::Event::Key {
                    key,
                    pressed,
                    repeat: false,
                    ..
                } => {
                    rx.send_input(RemoteInputEvent::Key {
                        key_name: format!("{key:?}"),
                        pressed: *pressed,
                    });
                }
                _ => {}
            }
        }
    });
}
