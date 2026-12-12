use anyhow::Result;
use clap::Parser;
use deckcast_app_core::{
    AppSettings, HostConfig, HostHandle, ReceiverConnectParams, ReceiverHandle,
};
use deckcast_discovery::{
    list_network_interfaces, render_qr_ascii, select_best_interface, DiscoveryService,
    LocalServiceAnnouncement,
};
use deckcast_media_engine::{
    run_system_diagnostics, AudioControlState, DiagnosticStatus, LatestFrameSlot,
};
use deckcast_protocol::{
    generate_pin, AppMode, ConnectionUri, DisplayMode, QualityPreset, StreamConfig, StreamStats,
    VideoCodec, DEFAULT_CONTROL_PORT,
};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

#[derive(Debug, Parser)]
#[command(
    name = "deckcast-cli",
    about = "DeckCast headless CLI prototype for verifying discovery, diagnostics, and Host/Receiver streaming"
)]
struct Cli {
    /// Run as Host (Share Screen)
    #[arg(long)]
    host: bool,

    /// Run as Receiver connecting to HOST[:PORT] (e.g. 192.168.1.42 or 192.168.1.42:53317)
    #[arg(long, value_name = "HOST[:PORT]")]
    receiver: Option<String>,

    /// Run hardware, PipeWire, and network diagnostics and exit
    #[arg(long)]
    diagnostics: bool,

    /// Discover DeckCast devices over mDNS for 5 seconds and exit
    #[arg(long)]
    discover: bool,

    /// Control port (default: 53317)
    #[arg(long, default_value_t = DEFAULT_CONTROL_PORT)]
    port: u16,

    /// 6-digit pairing PIN (auto-generated on host unless --no-pin)
    #[arg(long)]
    pin: Option<String>,

    /// Disable PIN requirement in Host mode
    #[arg(long)]
    no_pin: bool,

    /// Use synthetic test pattern video + tone instead of real screen capture
    #[arg(long)]
    test_pattern: bool,

    /// Request Extended Second Display mode (degrades gracefully to Mirror if unsupported)
    #[arg(long)]
    extend: bool,

    /// Quality preset: gaming, balanced, desktop
    #[arg(long, default_value = "balanced")]
    preset: String,

    /// Stream width
    #[arg(long, default_value_t = 1280)]
    width: u32,

    /// Stream height
    #[arg(long, default_value_t = 800)]
    height: u32,

    /// Target FPS
    #[arg(long)]
    fps: Option<u32>,

    /// Codec: h264 or hevc
    #[arg(long, default_value = "h264")]
    codec: String,

    /// Disable audio streaming
    #[arg(long)]
    no_audio: bool,

    /// Allow remote keyboard/mouse input on Host
    #[arg(long)]
    allow_input: bool,

    /// Auto-exit Receiver after N seconds (useful for automated verification)
    #[arg(long)]
    duration_secs: Option<u64>,
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info".into()),
        )
        .init();

    let cli = Cli::parse();
    let settings = AppSettings::load();
    let diag = run_system_diagnostics();

    if cli.diagnostics {
        println!("=== DeckCast System Diagnostics ===");
        println!("OS:      {}", diag.os_name);
        println!("Session: {}", diag.session_type);
        println!("SteamOS: {} | Gamescope: {}", diag.is_steamos, diag.is_gamescope);
        println!("\nChecks:");
        for c in &diag.checks {
            let icon = match c.status {
                DiagnosticStatus::Ok => "[OK]  ",
                DiagnosticStatus::Warn => "[WARN]",
                DiagnosticStatus::Missing => "[MISS]",
            };
            println!("  {icon} {:28} — {}", c.title, c.detail);
            if let Some(tip) = &c.fix_tip {
                println!("         Tip: {tip}");
            }
        }
        println!("\nNetwork Interfaces (ranked by lowest latency):");
        for iface in list_network_interfaces() {
            println!(
                "  - {:14} {:15}/{} ({:?}, speed={:?} Mbps)",
                iface.name, iface.ip, iface.prefix_len, iface.kind, iface.speed_mbps
            );
        }
        return Ok(());
    }

    if cli.discover {
        println!("Scanning local network for _deckcast._tcp.local. (5 seconds)...");
        let disc = DiscoveryService::start(settings.device_id.clone())?;
        tokio::time::sleep(Duration::from_secs(5)).await;
        let devices = disc.list_devices();
        if devices.is_empty() {
            println!("No DeckCast peers discovered yet.");
        } else {
            for d in devices {
                println!(
                    "  * {} ({:?}) — {}:{} [{} | HW: {} | PIN: {}]",
                    d.device_name,
                    d.mode,
                    d.ip,
                    d.port,
                    d.interface_kind.label(),
                    d.hw_encoder,
                    if d.pin_required { "Yes" } else { "No" }
                );
            }
        }
        return Ok(());
    }

    if cli.host {
        let pin = if cli.no_pin {
            None
        } else {
            Some(cli.pin.clone().unwrap_or_else(generate_pin))
        };

        let host_stats = Arc::new(RwLock::new(StreamStats::default()));
        let mut host = HostHandle::start(
            HostConfig {
                device_id: settings.device_id.clone(),
                device_name: settings.device_name.clone(),
                bind_port: cli.port,
                pin: pin.clone(),
                allow_remote_input: cli.allow_input,
                force_test_pattern: cli.test_pattern,
            },
            diag.clone(),
            Arc::clone(&host_stats),
        )
        .await?;

        let _disc = DiscoveryService::start(settings.device_id.clone()).ok().map(|d| {
            let _ = d.announce(&LocalServiceAnnouncement {
                device_id: settings.device_id.clone(),
                device_name: settings.device_name.clone(),
                os_label: diag.os_name.clone(),
                mode: AppMode::Host,
                control_port: host.bound_port,
                hw_encoder: diag.best_hw_encoder_label(),
                pin_required: pin.is_some(),
            });
            d
        });

        let best_ip = select_best_interface()
            .map(|i| i.ip.to_string())
            .unwrap_or_else(|| "127.0.0.1".into());
        let uri = ConnectionUri {
            host: best_ip.clone(),
            port: host.bound_port,
            pin: pin.clone(),
            name: Some(settings.device_name.clone()),
        };

        println!("=== DeckCast Host Ready ===");
        println!("Device:  {}", settings.device_name);
        println!("Address: {}:{}", best_ip, host.bound_port);
        println!("PIN:     {}", pin.as_deref().unwrap_or("(disabled)"));
        println!("URI:     {}", uri.to_uri_string());
        if let Ok(qr) = render_qr_ascii(&uri) {
            println!("\n{qr}");
        }
        println!("Press Ctrl+C to stop Host...");

        let mut ticker = tokio::time::interval(Duration::from_secs(2));
        loop {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {
                    println!("\nStopping DeckCast Host...");
                    break;
                }
                _ = ticker.tick() => {
                    if let Ok(st) = host_stats.read() {
                        if st.fps > 0.0 {
                            println!(
                                "[Host] {:.1} FPS | {:.2} Mbps | {}x{} | {}",
                                st.fps, st.bitrate_mbps, st.width, st.height, st.codec_label
                            );
                        }
                    }
                }
            }
        }
        host.stop();
        return Ok(());
    }

    if let Some(target) = cli.receiver {
        let (host_ip, port) = if let Some((h, p)) = target.rsplit_once(':') {
            (h.to_string(), p.parse::<u16>().unwrap_or(cli.port))
        } else {
            (target, cli.port)
        };

        let mut stream_cfg = StreamConfig {
            width: cli.width,
            height: cli.height,
            display_mode: if cli.extend {
                DisplayMode::Extend
            } else {
                DisplayMode::Mirror
            },
            audio_enabled: !cli.no_audio,
            input_forwarding_enabled: cli.allow_input,
            use_test_pattern: cli.test_pattern,
            ..StreamConfig::default()
        };

        match cli.preset.to_ascii_lowercase().as_str() {
            "gaming" => QualityPreset::Gaming.apply_to(&mut stream_cfg),
            "desktop" | "coding" => QualityPreset::DesktopCoding.apply_to(&mut stream_cfg),
            _ => QualityPreset::Balanced.apply_to(&mut stream_cfg),
        }
        if let Some(fps) = cli.fps {
            stream_cfg.fps = fps;
        }
        stream_cfg.codec = if cli.codec.eq_ignore_ascii_case("hevc")
            || cli.codec.eq_ignore_ascii_case("h265")
        {
            VideoCodec::Hevc
        } else {
            VideoCodec::H264
        };

        let slot = LatestFrameSlot::new();
        let stats = Arc::new(RwLock::new(StreamStats::default()));
        let audio_ctl = AudioControlState::default();

        let mut rx = ReceiverHandle::connect(
            ReceiverConnectParams {
                device_id: settings.device_id.clone(),
                device_name: settings.device_name.clone(),
                host: host_ip,
                port,
                pin: cli.pin,
                stream_config: stream_cfg,
                headless_audio: cli.duration_secs.is_some(),
            },
            diag,
            slot.clone(),
            Arc::clone(&stats),
            audio_ctl,
        )
        .await?;

        println!("Connected! State: {:?}", rx.current_state());

        let started = Instant::now();
        let mut last_gen = 0u64;
        let mut received_frames = 0u64;
        let mut report_tick = tokio::time::interval(Duration::from_secs(1));

        loop {
            if let Some(limit) = cli.duration_secs {
                if started.elapsed() >= Duration::from_secs(limit) {
                    break;
                }
            }
            if slot.take_if_newer(&mut last_gen).is_some() {
                received_frames += 1;
            }
            tokio::select! {
                _ = tokio::signal::ctrl_c() => break,
                _ = report_tick.tick() => {
                    if let Ok(st) = stats.read() {
                        println!(
                            "[Receiver] {:.1} FPS | E2E {:.1} ms | RTT {:.1} ms | {:.2} Mbps | {}x{} | {} | frames={}",
                            st.fps, st.e2e_latency_ms, st.rtt_ms, st.bitrate_mbps,
                            st.width, st.height, st.codec_label, st.frames_decoded.max(received_frames)
                        );
                    }
                }
                _ = tokio::time::sleep(Duration::from_millis(10)) => {}
            }
        }

        rx.disconnect();
        println!("Receiver stopped cleanly (frames received: {received_frames}).");
        return Ok(());
    }

    println!("Run with --diagnostics, --discover, --host, or --receiver <HOST[:PORT]> (see --help).");
    Ok(())
}
