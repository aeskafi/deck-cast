use crate::theme::{badge, card_frame, Palette};
use deckcast_discovery::list_network_interfaces;
use deckcast_media_engine::{DiagnosticReport, DiagnosticStatus};
use egui::{Color32, RichText, ScrollArea};

pub struct DiagnosticsModalAction {
    pub rerun_requested: bool,
}

pub fn show_diagnostics_modal(
    ctx: &egui::Context,
    open: &mut bool,
    report: &DiagnosticReport,
    p: Palette,
) -> DiagnosticsModalAction {
    let mut rerun_requested = false;
    if !*open {
        return DiagnosticsModalAction { rerun_requested };
    }

    egui::Window::new("Smart System Diagnostics")
        .open(open)
        .resizable(true)
        .collapsible(false)
        .default_size([720.0, 520.0])
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!("{} • Session: {}", report.os_name, report.session_type))
                        .strong(),
                );
                if report.is_steamos {
                    badge(ui, "SteamOS", p.accent);
                }
                if report.is_gamescope {
                    badge(ui, "Gaming Mode (gamescope)", p.warn);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("Re-run Checks").clicked() {
                        rerun_requested = true;
                    }
                });
            });

            ui.add_space(8.0);
            ScrollArea::vertical().max_height(430.0).show(ui, |ui| {
                for check in &report.checks {
                    card_frame(p).show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let (label, color) = match check.status {
                                DiagnosticStatus::Ok => ("READY", p.ok),
                                DiagnosticStatus::Warn => ("FALLBACK / OPTIONAL", p.warn),
                                DiagnosticStatus::Missing => ("MISSING", p.danger),
                            };
                            badge(ui, label, color);
                            ui.label(RichText::new(&check.title).strong().size(15.0));
                        });
                        ui.add_space(4.0);
                        ui.label(RichText::new(&check.detail).color(p.text_muted));
                        if let Some(tip) = &check.fix_tip {
                            ui.add_space(4.0);
                            egui::Frame::none()
                                .fill(Color32::from_rgba_unmultiplied(
                                    p.warn.r(),
                                    p.warn.g(),
                                    p.warn.b(),
                                    22,
                                ))
                                .rounding(egui::Rounding::same(6.0))
                                .inner_margin(egui::Margin::same(8.0))
                                .show(ui, |ui| {
                                    ui.horizontal_wrapped(|ui| {
                                        ui.label(RichText::new("Fix tip:").strong().color(p.warn));
                                        ui.label(RichText::new(tip).monospace().size(12.5));
                                    });
                                });
                        }
                    });
                    ui.add_space(6.0);
                }

                ui.add_space(6.0);
                ui.label(RichText::new("Network Interfaces (Auto-Ranked by Latency)").strong());
                ui.add_space(4.0);
                let ifaces = list_network_interfaces();
                card_frame(p).show(ui, |ui| {
                    if ifaces.is_empty() {
                        ui.label(RichText::new("No active IPv4 interfaces detected.").color(p.text_muted));
                    } else {
                        for (idx, iface) in ifaces.iter().enumerate() {
                            ui.horizontal(|ui| {
                                let color = if idx == 0 { p.ok } else { p.text_muted };
                                badge(ui, iface.kind.label(), color);
                                ui.label(RichText::new(&iface.name).monospace().strong());
                                ui.label(RichText::new(format!("{}/{}", iface.ip, iface.prefix_len)).monospace());
                                if let Some(spd) = iface.speed_mbps {
                                    ui.label(RichText::new(format!("{spd} Mbps")).color(p.ok));
                                }
                            });
                        }
                    }
                });
            });
        });

    DiagnosticsModalAction { rerun_requested }
}
