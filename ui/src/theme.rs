use egui::{
    Color32, FontData, FontDefinitions, FontFamily, FontId, Margin, RichText, Rounding, Stroke,
    Style, TextStyle, Visuals,
};
use std::path::Path;
use std::sync::Arc;

#[derive(Debug, Clone, Copy)]
pub struct Palette {
    pub bg: Color32,
    pub surface: Color32,
    pub surface_elevated: Color32,
    pub surface_recessed: Color32,
    pub border: Color32,
    pub border_subtle: Color32,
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
            bg: Color32::from_rgb(11, 14, 20),
            surface: Color32::from_rgb(19, 24, 35),
            surface_elevated: Color32::from_rgb(28, 35, 51),
            surface_recessed: Color32::from_rgb(14, 18, 26),
            border: Color32::from_rgb(42, 52, 74),
            border_subtle: Color32::from_rgb(31, 39, 56),
            text_primary: Color32::from_rgb(241, 245, 249),
            text_muted: Color32::from_rgb(148, 163, 184),
            accent: Color32::from_rgb(78, 140, 255),
            ok: Color32::from_rgb(34, 197, 94),
            warn: Color32::from_rgb(245, 158, 11),
            danger: Color32::from_rgb(239, 68, 68),
        }
    }

    pub fn light() -> Self {
        Self {
            bg: Color32::from_rgb(244, 246, 250),
            surface: Color32::from_rgb(255, 255, 255),
            surface_elevated: Color32::from_rgb(237, 242, 249),
            surface_recessed: Color32::from_rgb(241, 245, 249),
            border: Color32::from_rgb(209, 218, 232),
            border_subtle: Color32::from_rgb(226, 232, 240),
            text_primary: Color32::from_rgb(15, 23, 42),
            text_muted: Color32::from_rgb(100, 116, 139),
            accent: Color32::from_rgb(37, 99, 235),
            ok: Color32::from_rgb(22, 163, 74),
            warn: Color32::from_rgb(217, 119, 6),
            danger: Color32::from_rgb(220, 38, 38),
        }
    }
}

/// Load crisp native system sans-serif & monospace fonts when present on SteamOS, Debian, macOS, or Windows,
/// falling back seamlessly to egui's bundled fonts.
pub fn configure_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();

    let sans_candidates = [
        "/usr/share/fonts/truetype/inter/Inter-Regular.ttf",
        "/usr/share/fonts/noto/NotoSans-Regular.ttf",
        "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
        "/usr/share/fonts/opentype/cantarell/Cantarell-Regular.otf",
        "/usr/share/fonts/truetype/ubuntu/Ubuntu-R.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        "/usr/share/fonts/TTF/DejaVuSans.ttf",
        "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
        "/System/Library/Fonts/SFNS.ttf",
        "C:\\Windows\\Fonts\\segoeui.ttf",
    ];
    for path in sans_candidates {
        if Path::new(path).exists() {
            if let Ok(bytes) = std::fs::read(path) {
                fonts
                    .font_data
                    .insert("deckcast_sans".into(), Arc::new(FontData::from_owned(bytes)));
                fonts
                    .families
                    .entry(FontFamily::Proportional)
                    .or_default()
                    .insert(0, "deckcast_sans".into());
                break;
            }
        }
    }

    let mono_candidates = [
        "/usr/share/fonts/truetype/jetbrains-mono/JetBrainsMono-Regular.ttf",
        "/usr/share/fonts/TTF/JetBrainsMono-Regular.ttf",
        "/usr/share/fonts/noto/NotoSansMono-Regular.ttf",
        "/usr/share/fonts/truetype/noto/NotoSansMono-Regular.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
        "/usr/share/fonts/TTF/DejaVuSansMono.ttf",
        "/usr/share/fonts/truetype/liberation/LiberationMono-Regular.ttf",
        "/System/Library/Fonts/Menlo.ttc",
        "C:\\Windows\\Fonts\\consola.ttf",
    ];
    for path in mono_candidates {
        if Path::new(path).exists() {
            if let Ok(bytes) = std::fs::read(path) {
                fonts
                    .font_data
                    .insert("deckcast_mono".into(), Arc::new(FontData::from_owned(bytes)));
                fonts
                    .families
                    .entry(FontFamily::Monospace)
                    .or_default()
                    .insert(0, "deckcast_mono".into());
                break;
            }
        }
    }

    ctx.set_fonts(fonts);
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
    style.visuals.extreme_bg_color = p.surface_recessed;
    style.visuals.widgets.noninteractive.bg_fill = p.surface;
    style.visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, p.border_subtle);
    style.visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, p.text_primary);
    style.visuals.widgets.inactive.bg_fill = p.surface_elevated;
    style.visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, p.border);
    style.visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, p.text_primary);
    style.visuals.widgets.inactive.rounding = Rounding::same(9.0);
    style.visuals.widgets.hovered.bg_fill = p.surface_elevated;
    style.visuals.widgets.hovered.bg_stroke = Stroke::new(1.3, p.accent);
    style.visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, p.text_primary);
    style.visuals.widgets.hovered.rounding = Rounding::same(9.0);
    style.visuals.widgets.active.bg_fill = p.accent;
    style.visuals.widgets.active.fg_stroke = Stroke::new(1.2, Color32::WHITE);
    style.visuals.widgets.active.rounding = Rounding::same(9.0);
    style.visuals.selection.bg_fill = p.accent.linear_multiply(0.32);
    style.visuals.selection.stroke = Stroke::new(1.5, p.accent);
    style.visuals.window_rounding = Rounding::same(14.0);
    style.visuals.window_stroke = Stroke::new(1.0, p.border);

    // Clean, legible typographic scale for Steam Deck 1280x800 & HiDPI laptops
    style.text_styles.insert(TextStyle::Heading, FontId::proportional(19.0));
    style.text_styles.insert(TextStyle::Body, FontId::proportional(14.0));
    style.text_styles.insert(TextStyle::Button, FontId::proportional(14.0));
    style.text_styles.insert(TextStyle::Small, FontId::proportional(12.0));
    style.text_styles.insert(TextStyle::Monospace, FontId::monospace(13.5));

    style.spacing.item_spacing = egui::vec2(10.0, 9.0);
    style.spacing.button_padding = egui::vec2(14.0, 8.0);
    style.spacing.window_margin = Margin::same(16.0);
    style.spacing.scroll.bar_width = 8.0;

    ctx.set_style(style);
    p
}

pub fn card_frame(p: Palette) -> egui::Frame {
    egui::Frame::none()
        .fill(p.surface)
        .stroke(Stroke::new(1.0, p.border_subtle))
        .rounding(Rounding::same(12.0))
        .inner_margin(Margin::same(16.0))
}

pub fn recessed_frame(p: Palette) -> egui::Frame {
    egui::Frame::none()
        .fill(p.surface_recessed)
        .stroke(Stroke::new(1.0, p.border_subtle))
        .rounding(Rounding::same(10.0))
        .inner_margin(Margin::symmetric(12.0, 10.0))
}

pub fn section_header(ui: &mut egui::Ui, title: &str, subtitle: Option<&str>, p: Palette) {
    ui.label(RichText::new(title).size(16.5).strong().color(p.text_primary));
    if let Some(sub) = subtitle {
        ui.label(RichText::new(sub).size(12.5).color(p.text_muted));
    }
    ui.add_space(6.0);
}

pub fn badge(ui: &mut egui::Ui, text: &str, color: Color32) {
    let bg = Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 32);
    let stroke = Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 105);
    egui::Frame::none()
        .fill(bg)
        .stroke(Stroke::new(1.0, stroke))
        .rounding(Rounding::same(12.0))
        .inner_margin(Margin::symmetric(9.0, 3.0))
        .show(ui, |ui| {
            ui.label(RichText::new(text).color(color).size(11.5).strong());
        });
}
