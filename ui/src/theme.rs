use egui::{Color32, FontId, Margin, Rounding, Stroke, Style, TextStyle, Visuals};

#[derive(Debug, Clone, Copy)]
pub struct Palette {
    pub bg: Color32,
    pub surface: Color32,
    pub surface_elevated: Color32,
    pub border: Color32,
    pub text_primary: Color32,
    pub text_muted: Color32,
    pub accent: Color32,
    pub ok: Color32,
    pub warn: Color32,
    pub danger: Color32,
}

impl Palette {
    pub fn dark() -> Self {
        Self {
            bg: Color32::from_rgb(13, 15, 20),
            surface: Color32::from_rgb(20, 24, 33),
            surface_elevated: Color32::from_rgb(28, 33, 46),
            border: Color32::from_rgb(44, 51, 68),
            text_primary: Color32::from_rgb(237, 241, 248),
            text_muted: Color32::from_rgb(148, 160, 184),
            accent: Color32::from_rgb(79, 139, 255),
            ok: Color32::from_rgb(34, 197, 94),
            warn: Color32::from_rgb(245, 158, 11),
            danger: Color32::from_rgb(239, 68, 68),
        }
    }

    pub fn light() -> Self {
        Self {
            bg: Color32::from_rgb(243, 245, 249),
            surface: Color32::from_rgb(255, 255, 255),
            surface_elevated: Color32::from_rgb(235, 239, 247),
            border: Color32::from_rgb(212, 219, 231),
            text_primary: Color32::from_rgb(17, 24, 39),
            text_muted: Color32::from_rgb(94, 107, 130),
            accent: Color32::from_rgb(37, 99, 235),
            ok: Color32::from_rgb(22, 163, 74),
            warn: Color32::from_rgb(217, 119, 6),
            danger: Color32::from_rgb(220, 38, 38),
        }
    }
}

pub fn apply_theme(ctx: &egui::Context, dark_mode: bool) -> Palette {
    let p = if dark_mode {
        Palette::dark()
    } else {
        Palette::light()
    };

    let mut style: Style = (*ctx.style()).clone();
    style.visuals = if dark_mode {
        Visuals::dark()
    } else {
        Visuals::light()
    };

    style.visuals.panel_fill = p.bg;
    style.visuals.window_fill = p.surface;
    style.visuals.faint_bg_color = p.surface_elevated;
    style.visuals.extreme_bg_color = p.bg;
    style.visuals.widgets.noninteractive.bg_fill = p.surface;
    style.visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, p.border);
    style.visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, p.text_primary);
    style.visuals.widgets.inactive.bg_fill = p.surface_elevated;
    style.visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, p.border);
    style.visuals.widgets.inactive.rounding = Rounding::same(8.0);
    style.visuals.widgets.hovered.bg_fill = p.surface_elevated;
    style.visuals.widgets.hovered.bg_stroke = Stroke::new(1.2, p.accent);
    style.visuals.widgets.hovered.rounding = Rounding::same(8.0);
    style.visuals.widgets.active.bg_fill = p.accent;
    style.visuals.widgets.active.rounding = Rounding::same(8.0);
    style.visuals.selection.bg_fill = p.accent.linear_multiply(0.35);
    style.visuals.selection.stroke = Stroke::new(1.5, p.accent);
    style.visuals.window_rounding = Rounding::same(12.0);

    // Readable typography tuned for Steam Deck 1280x800 and HiDPI laptops
    style.text_styles.insert(TextStyle::Heading, FontId::proportional(20.0));
    style.text_styles.insert(TextStyle::Body, FontId::proportional(14.5));
    style.text_styles.insert(TextStyle::Button, FontId::proportional(14.5));
    style.text_styles.insert(TextStyle::Small, FontId::proportional(12.0));
    style.text_styles.insert(TextStyle::Monospace, FontId::monospace(13.5));

    style.spacing.item_spacing = egui::vec2(10.0, 8.0);
    style.spacing.button_padding = egui::vec2(14.0, 8.0);
    style.spacing.window_margin = Margin::same(14.0);

    ctx.set_style(style);
    p
}

pub fn card_frame(p: Palette) -> egui::Frame {
    egui::Frame::none()
        .fill(p.surface)
        .stroke(Stroke::new(1.0, p.border))
        .rounding(Rounding::same(10.0))
        .inner_margin(Margin::same(14.0))
}

pub fn badge(ui: &mut egui::Ui, text: &str, color: Color32) {
    let bg = Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 36);
    egui::Frame::none()
        .fill(bg)
        .stroke(Stroke::new(1.0, Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 110)))
        .rounding(Rounding::same(12.0))
        .inner_margin(Margin::symmetric(8.0, 3.0))
        .show(ui, |ui| {
            ui.label(egui::RichText::new(text).color(color).size(12.0).strong());
        });
}
