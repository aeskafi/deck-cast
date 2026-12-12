mod app;
mod diagnostics_modal;
mod gamepad;
mod qr_modal;
mod theme;
mod viewport;

use anyhow::Result;
use app::DeckCastApp;
use clap::Parser;
use deckcast_protocol::AppMode;
use std::sync::Arc;

#[derive(Debug, Parser)]
#[command(
    name = "deckcast",
    version,
    about = "DeckCast — Low-latency multi-platform network external display (SteamOS & Debian first)"
)]
struct UiCli {
    /// Launch directly in 'host' or 'receiver' mode
    #[arg(long)]
    mode: Option<String>,

    /// Auto-connect to a Host IP[:PORT] or deckcast:// URI on startup
    #[arg(long)]
    connect: Option<String>,

    /// Start in borderless fullscreen mode
    #[arg(long)]
    fullscreen: bool,

    /// Enable synthetic test pattern source (for testing/benchmarking)
    #[arg(long)]
    test_pattern: bool,
}

fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info".into()),
        )
        .init();

    let cli = UiCli::parse();
    let initial_mode = cli.mode.as_deref().and_then(|m| match m.to_ascii_lowercase().as_str() {
        "host" => Some(AppMode::Host),
        "receiver" | "display" => Some(AppMode::Receiver),
        _ => None,
    });

    let rt = Arc::new(tokio::runtime::Runtime::new()?);

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("DeckCast — Network External Display")
            .with_inner_size([1160.0, 740.0])
            .with_min_inner_size([620.0, 500.0])
            .with_fullscreen(cli.fullscreen),
        ..Default::default()
    };

    eframe::run_native(
        "DeckCast",
        options,
        Box::new(move |cc| {
            theme::configure_fonts(&cc.egui_ctx);
            Ok(Box::new(DeckCastApp::new(
                rt,
                initial_mode,
                cli.connect,
                cli.test_pattern,
                cli.fullscreen,
            )))
        }),
    )
    .map_err(|e| anyhow::anyhow!("eframe error: {e}"))?;

    Ok(())
}
