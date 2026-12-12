# DeckCast Architecture & Technical Specification

DeckCast is a modular, cross-platform, ultra-low-latency network external display application built first for **Steam Deck OLED (SteamOS / Arch Linux — Gaming Mode & Desktop Mode)** and **Debian Linux**, with clean platform adapters for **Linux (Arch/Debian/Fedora), Windows, and macOS**.

---

## 1. Stack Selection & Justification

| Layer | Technology | Rationale |
|---|---|---|
| **Core Language & Workspace** | **Rust** (Cargo multi-crate workspace) | Memory-safe, predictable low-latency frame scheduling, single native binary, zero GC pauses, native cross-compilation support. |
| **Native GPU UI & Video Viewport** | **`eframe` / `egui` (`glow` OpenGL GPU renderer)** | Directly solves two critical SteamOS + low-latency pitfalls of WebView/Tauri shells: (1) avoids `libwebkit2gtk-4.1` DMA-BUF black-screen crashes under SteamOS `gamescope` and AppImage glibc/libsoup ABI mismatches between Debian and Arch; (2) uploads hardware-decoded video frames straight to an OpenGL texture in the same GPU pass as the auto-hiding floating toolbar and Performance HUD (<1 ms render overhead, zero WebView IPC/canvas bottlenecks). |
| **Hardware Media Engine** | **Modular Rust pipeline (`media-engine`)** orchestrating **FFmpeg** (primary) & **GStreamer** (optional PipeWire native path) | Out-of-the-box support for **VA-API** (Steam Deck AMD Van Gogh APU & Intel/AMD Debian laptops), **NVENC/NVDEC**, **VideoToolbox** (macOS), **D3D11VA/AMF/QSV/MF** (Windows), with automatic graceful fallback to ultrafast zerolatency software H.264/HEVC. |
| **Capture Backends** | **PipeWire + XDG Desktop Portal (`ScreenCast`)** (primary Linux), X11 SHM/XWayland fallback, DRM/KMS & Synthetic Test Pattern, plus Windows DXGI & macOS ScreenCaptureKit traits | Works smoothly on Wayland, KDE Plasma, GNOME, and SteamOS without root privileges or modifying `/`. |
| **Discovery & Routing** | **mDNS / Zeroconf (`mdns-sd`)** (`_deckcast._tcp.local.`) + Interface Latency Scorer | Zero-config LAN discovery with automatic interface ranking: Direct USB-C Ethernet > Wired Ethernet > Wi-Fi 5/6 GHz > VPN/Virtual. |
| **Control & Media Transport** | **TCP JSON Control Plane (`:53317`)** + **UDP Low-Latency Fragmented Media Plane (`:53318` video, `:53319` audio)** | Zero head-of-line blocking for video/audio frames, MTU-safe (1200 B) fragmentation, capture-timestamp RTT/E2E latency telemetry, automatic IDR keyframe recovery, and optional 6-digit PIN pairing. |
| **Steam Deck Gamepad Input** | Pure-Rust Linux `/dev/input/js*` reader + keyboard/D-pad focus navigation | Works in both Gaming Mode (`gamescope` / Steam Input) and Desktop Mode with zero extra C library dependencies (`libudev-dev` not required). |

---

## 2. Repository Layout

```text
/
├── Cargo.toml                     # Rust workspace manifest
├── crates/
│   ├── protocol/                  # Control messages, 6-digit PIN pairing, presets, UDP media framing, stats schema
│   ├── discovery/                 # mDNS (_deckcast._tcp.local.), QR URI codec, interface priority scorer
│   ├── media-engine/              # Trait abstractions & implementations: Capture, HW Codec, Audio, UDP Transport, Diagnostics
│   ├── display-manager/           # Monitor enumeration + KDE/X11/Portal Virtual Display adapters (graceful Mirror fallback)
│   ├── input-bridge/              # Optional Receiver->Host input forwarding (Linux uinput / XDG RemoteDesktop / X11, Win/Mac traits)
│   └── app-core/                  # Host & Receiver async state machines, session orchestrator, CLI runner (--host / --receiver)
├── ui/                            # Native GPU UI (Host view, Receiver viewport, auto-hide toolbar, HUD, Diagnostics, Gamepad nav)
├── packaging/
│   ├── appimage/                  # Portable SteamOS & Debian AppImage builder (runs 100% under /home/deck/)
│   ├── deb/                       # Debian .deb package builder & metadata
│   └── steamos/                   # Steam Deck desktop shortcut & Non-Steam Game Gaming Mode installer scripts
├── .github/workflows/
│   ├── ci.yml                     # Lint, unit/integration tests on every push/PR
│   └── release.yml                # Multi-platform release builds (.deb, .AppImage, Windows .msi/.exe, macOS .dmg) on v* tags
├── ARCHITECTURE.md                # This document
└── README.md                      # Quickstart, Steam Deck + Debian testing guide, troubleshooting
```

---

## 3. Media Pipeline Design

### 3.1 Host (Sender) Pipeline
```text
[Screen Capture Backend]                 [Hardware Video Encoder]              [UDP Media Transport]
  PipeWire/XDG Portal (Wayland/SteamOS)    1. VA-API (h264_vaapi / hevc_vaapi)   Annex-B Access Unit
  X11 / XWayland (x11grab fallback)    ──► 2. NVENC  (h264_nvenc  / hevc_nvenc)──► MTU-safe 1200B chunks
  Synthetic Pattern (CLI/CI test)          3. VideoToolbox / AMF / QSV / MF      FrameID + Timestamp(µs)
  DXGI (Win) / ScreenCaptureKit (Mac)      4. SW libx264/libx265 zerolatency     UDP :53318 (zero HoL)
                                           Flags: -bf 0, short GOP, zerolatency

[System Audio Capture]                   [Audio Framing]                       [UDP Audio Transport]
  PipeWire / PulseAudio Monitor        ──► 48kHz stereo s16le (10ms chunks)  ──► UDP :53319
```

### 3.2 Receiver (Display) Pipeline
```text
[UDP Media Transport :53318] ──► [Jitter-Free Frame Reassembler] ──► [Hardware Video Decoder]
                                   (drops stale incomplete frames,     1. VA-API / NVDEC / VT / D3D11VA
                                    triggers IDR request on loss)      2. SW H.264/HEVC (-flags low_delay)
                                                                                  │
                                                                                  ▼
[UDP Audio Transport :53319] ──► [Audio Player + Mute/Volume]      [Latest-Frame Triple Buffer]
                                                                                  │
                                                                                  ▼
                                                                   [OpenGL GPU Texture Upload]
                                                                    + Floating Auto-Hide Toolbar
                                                                    + Real-Time Performance HUD
                                                                    + Optional Mouse/KB Capture
```

### 3.3 Quality Presets
| Preset | Target FPS | Default Bitrate | Codec Default | Priority |
|---|---|---|---|---|
| **Gaming (Ultra-Low Latency)** | 60 / 90 FPS | 18 Mbps | H.264 (VA-API/HW) | Minimum glass-to-glass latency, short GOP (`g=30`) |
| **Balanced** | 60 FPS | 12 Mbps | H.264 (VA-API/HW) | Balanced smoothness & sharpness (`g=60`) |
| **Desktop / Coding (Sharp Text)** | 60 FPS (or 30) | 28 Mbps | H.264 / HEVC | High bitrate, sharp text rendering, crisp 1:1 scaling |
| **Custom (Advanced Drawer)** | 15–120 FPS | 2–80 Mbps | H.264 / HEVC | Full manual resolution, FPS, bitrate, codec override |

---

## 4. UI / UX Wireframe Plan

Designed dark-mode-first (with instant Light Mode toggle), clean typography, SteamOS / GNOME / Linear aesthetic, legible at **1280×800** (Steam Deck OLED native resolution) with **Gamepad D-pad/A/B**, keyboard, touch, and mouse support.

### 4.1 Main Workspace (3-Click Flow)
```text
┌──────────────────────────────────────────────────────────────────────────────┐
│  ● DeckCast    [ Share Screen (Host) | Use as Display (Receiver) ]  ☀  🩺  ⚙ │
├──────────────────────────────────────────────┬───────────────────────────────┤
│  DISCOVERED DEVICES (mDNS Auto-Discovery)    │  SESSION & PRESETS            │
│  ┌────────────────────────────────────────┐  │  Display Mode:                │
│  │ 🖥  Lenovo-ThinkPad  [USB-C • 1000Mb]  │  │  (●) Mirror  ( ) Extend       │
│  │     192.168.100.2:53317 • VA-API Ready │  │  [i] Extend note if fallback  │
│  │                           [ Connect ]  │  │                               │
│  ├────────────────────────────────────────┤  │  Quality Preset:              │
│  │ 🎮  steamdeck        [Wi-Fi 5G • Ready]│  │  [⚡ Gaming] [⚖ Balanced]     │
│  │     192.168.1.42:53317 • PIN Enabled   │  │  [⌨ Desktop / Coding]         │
│  │                           [ Connect ]  │  │  ▸ Advanced (Res/FPS/Bitrate) │
│  └────────────────────────────────────────┘  │                               │
│                                              │  Security & Options:          │
│  MANUAL CONNECT / QR CODE                    │  [✓] Require 6-digit PIN      │
│  [ 192.168.1.42:53317 ] [ PIN ] [ Connect ]  │  [✓] Stream System Audio      │
│  [ Show Pairing QR ]                         │  [ ] Allow Remote Input       │
├──────────────────────────────────────────────┴───────────────────────────────┤
│  ● VA-API HW Encode Ready  ● PipeWire Active  ● eth0/usb0 1000 Mbps  [Diag]  │
└──────────────────────────────────────────────────────────────────────────────┘
```

### 4.2 Receiver Fullscreen Viewport (`F11` / Double-Click)
```text
┌──────────────────────────────────────────────────────────────────────────────┐
│            ┌────────────────────────────────────────────────────┐            │
│            │ [⏹ Disconnect] [⛶ Full] [Fit|Fill|1:1] [🔊] [⌨] [📊]│  ← Auto-hide
│            └────────────────────────────────────────────────────┘    on idle │
│                                                                              │
│                      LIVE HARDWARE-DECODED VIDEO SURFACE                     │
│                       (Direct OpenGL GPU Texture Render)                     │
│                                                                              │
│  ┌──────────────────────────────┐                                            │
│  │ 60.0 FPS │ 14.2 ms │ 14.8Mb │  ← Optional Performance HUD                 │
│  │ 1920x1080│ H264 VA-API (HW) │                                            │
│  └──────────────────────────────┘                                            │
└──────────────────────────────────────────────────────────────────────────────┘
```

---

## 5. Modular Extension Points

Every subsystem exposes a Rust trait so new backends can be added in isolation without modifying callers:
- `media_engine::CaptureBackend` — add DRM/KMS, PipeWire native `libpipewire`, DXGI, ScreenCaptureKit, or Decky Loader hooks.
- `media_engine::CodecBackend` — add AV1 (`av1_vaapi` / `av1_nvenc` / `libsvtav1`), Hardware Vulkan Video, etc.
- `media_engine::MediaTransport` — swap or add QUIC / WebRTC transport alongside low-latency UDP.
- `display_manager::VirtualDisplayBackend` — add KWin Wayland D-Bus virtual monitor, X11 RandR, Windows IddCx, macOS `CGVirtualDisplay`.
- `input_bridge::InputInjector` — add `libei`, `/dev/uinput`, XTest, Windows `SendInput`, macOS `CGEvent`.
