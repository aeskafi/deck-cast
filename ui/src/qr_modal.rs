use crate::theme::Palette;
use deckcast_discovery::generate_qr_matrix;
use deckcast_protocol::ConnectionUri;
use egui::{Color32, Pos2, Rect, RichText, Vec2};

pub fn show_qr_modal(ctx: &egui::Context, open: &mut bool, uri: &ConnectionUri, p: Palette) {
    if !*open {
        return;
    }
    let uri_string = uri.to_uri_string();

    egui::Window::new("Pair via QR Code or Manual URI")
        .open(open)
        .resizable(false)
        .collapsible(false)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .show(ctx, |ui| {
            ui.vertical_centered(|ui| {
                if let Some(pin) = &uri.pin {
                    ui.label(RichText::new("6-Digit Pairing PIN").color(p.text_muted));
                    ui.label(
                        RichText::new(pin)
                            .monospace()
                            .size(34.0)
                            .strong()
                            .color(p.accent),
                    );
                    ui.add_space(8.0);
                }

                if let Ok(matrix) = generate_qr_matrix(uri) {
                    let quiet = 2usize;
                    let total_modules = matrix.size + quiet * 2;
                    let px_size = 240.0f32;
                    let cell = px_size / total_modules as f32;

                    let (rect, _) =
                        ui.allocate_exact_size(Vec2::splat(px_size), egui::Sense::hover());
                    let painter = ui.painter();
                    painter.rect_filled(rect, egui::Rounding::same(8.0), Color32::WHITE);

                    for y in 0..matrix.size {
                        for x in 0..matrix.size {
                            if matrix.get(x, y) {
                                let min = Pos2::new(
                                    rect.min.x + (x + quiet) as f32 * cell,
                                    rect.min.y + (y + quiet) as f32 * cell,
                                );
                                let r = Rect::from_min_size(min, Vec2::splat(cell + 0.3));
                                painter.rect_filled(r, 0.0, Color32::BLACK);
                            }
                        }
                    }
                } else {
                    ui.label("Could not render QR code.");
                }

                ui.add_space(10.0);
                ui.label(RichText::new(&uri_string).monospace().size(12.0).color(p.text_muted));
                ui.add_space(6.0);
                if ui.button("Copy Connection URI").clicked() {
                    ctx.copy_text(uri_string);
                }
            });
        });
}
