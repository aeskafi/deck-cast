# DeckCast — Low-Latency Multi-Platform Network External Display

Turn any laptop or desktop (built first for **Debian Linux** and **Steam Deck OLED running SteamOS**) into a low-latency wireless or wired USB-C external display — either **Mirroring** the Host or acting as an **Extended Second Monitor**.

- **Unified App:** Every installation can act as **Host (Share Screen)** or **Display (Receiver)** with a single mode switch.
- **SteamOS Safe:** Runs 100% in user-space under `/home/deck/` — **never** requires `steamos-readonly disable` or `pacman`, and survives SteamOS updates.
- **Hardware Accelerated + Self-Healing:** Automatically probes **VA-API** (Steam Deck AMD VCN + Intel/AMD laptops), **NVENC/NVDEC**, **VideoToolbox**, and **D3D11VA/MF**. If a Wi-Fi UDP drop ever causes a hardware decoder driver fault, DeckCast automatically recovers in resilient low-latency software decode on the next keyframe (`≤ 0.5 s`) with zero permanent freeze.
- **Jitter-Free Low-Latency Opus Audio:** Streams system audio at 48 kHz stereo **128 kbps low-delay Opus** over a dedicated `TCP_NODELAY` channel with PipeWire/PulseAudio hardware-clock pacing and click-free ramped mute/volume control.
- **Resolution Auto-Fit, High-Acuity Rescaling & Live Switcher:** One-click **`Match This Screen (WxH)`** on the Receiver, **Lanczos** sharp text rescaling (`Desktop / Coding`), HiDPI physical-pixel-exact **`1:1`**, **`Fit` / `Fill` / `1:1` / `Stretch`** + **`Sharp` / `Smooth`** GPU texture filter, and a live **`Fit Window (W×H)`** / resolution switcher inside the floating viewport toolbar.
- **Native GPU Viewport, Responsive UI & Gamepad Support:** Dark-mode-first (with Light theme toggle), crisp system fonts, responsive layout from narrow tiled windows to Steam Deck `1280×800` and HiDPI screens, auto-hiding floating toolbar (`Disconnect`, `Fullscreen F11`, `Fit / Fill / 1:1`, `Resolution`, `Audio + Volume`, `Remote Input`, `Performance HUD`), PIN pairing popup, and Steam Deck gamepad navigation.

See [ARCHITECTURE.md](ARCHITECTURE.md) for module details and extension traits.

---

## 1. Quickstart (3-Click Flow)

1. Open **DeckCast** on both machines.
2. On your **Steam Deck** (or Host), select **Share Screen (Host)** → click **Start Sharing Screen** (note the 6-digit PIN or click **Show QR Code**).
3. On your **Debian Laptop** (or Receiver), select **Use as Display (Receiver)** → click **`Match This Screen`** if desired → click **Connect** next to the auto-discovered Host → enter the 6-digit PIN in the popup modal → streaming begins immediately!

---

## 2. Installing on Steam Deck OLED (SteamOS)

> Zero root access required. Everything installs under `/home/deck/Applications/DeckCast/`.

1. Switch to **Desktop Mode** (**STEAM button → Power → Switch to Desktop**) and open **Konsole**.
2. Download and run the user-space installer (short wrap-proof commands):
   ```bash
   mkdir -p ~/Downloads/deckcast
   cd ~/Downloads/deckcast
   BASE="https://github.com/aeskafi/deck-cast"
   REL="$BASE/releases/download/v0.1.4"
   curl -fLO "$REL/DeckCast-0.1.4-x86_64.AppImage"
   curl -fLO "$REL/install-steamos.sh"
   curl -fLO "$REL/add-to-steam.py"
   chmod +x DeckCast-0.1.4-x86_64.AppImage \
     install-steamos.sh add-to-steam.py
   bash install-steamos.sh \
     ./DeckCast-0.1.4-x86_64.AppImage
   ```
3. This automatically:
   - Installs `/home/deck/Applications/DeckCast/DeckCast.AppImage`
   - Adds a **Desktop shortcut** (`~/Desktop/DeckCast.desktop`)
   - Registers **DeckCast** as a **Non-Steam Game** for **Gaming Mode** (**Library → Non-Steam → DeckCast**)
   - Runs automatic VA-API, PipeWire, audio, and network diagnostics

*(Manual Gaming Mode fallback: in Desktop Mode open **Steam → Games → Add a Non-Steam Game → Browse → `/home/deck/Applications/DeckCast/DeckCast.AppImage`**.)*

### Gaming Mode vs. Desktop Mode
- **Gaming Mode (`gamescope`):** Mirror Mode with full gamepad navigation (`LB/RB` switch Host/Receiver, `A` start/connect, `B` back/disconnect, `X` fullscreen, `Y` HUD). Requesting Extended Mode gracefully degrades to Mirror Mode with an on-screen notice.
- **Desktop Mode (KDE Plasma):** Supports **Mirror Mode**, **Extended Second Display** (via KWin virtual output), **XDG ScreenCast Portal** (Wayland) & safe auto-scaled X11 capture, and optional remote mouse/keyboard control.

---

## 3. Installing on Debian / Ubuntu Linux

### Option A — Installable `.deb` Package (Recommended)
Automatically installs required media, PipeWire/PulseAudio, and GStreamer runtime dependencies:

```bash
BASE="https://github.com/aeskafi/deck-cast"
REL="$BASE/releases/download/v0.1.4"
curl -fLo /tmp/deckcast.deb \
  "$REL/deckcast_0.1.4_amd64.deb"
sudo apt install /tmp/deckcast.deb
```
*(Or using GitHub CLI `gh`)*:
```bash
gh release download v0.1.4 \
  -R aeskafi/deck-cast \
  -p "deckcast_0.1.4_amd64.deb" \
  -D /tmp --clobber
sudo apt install /tmp/deckcast.deb
```

### Option B — Portable AppImage (No `sudo` required)
```bash
BASE="https://github.com/aeskafi/deck-cast"
REL="$BASE/releases/download/v0.1.4"
curl -fLO "$REL/DeckCast-0.1.4-x86_64.AppImage"
chmod +x DeckCast-0.1.4-x86_64.AppImage
./DeckCast-0.1.4-x86_64.AppImage
```

---

## 4. Testing Guide: Steam Deck OLED ↔ Debian Laptop

### A. Over 5 GHz / Wi-Fi 6 (Zero-Config)
1. Connect both machines to the same local Wi-Fi network (avoid AP-isolated guest SSIDs).
2. On Steam Deck: **Share Screen (Host)** → **Start Sharing Screen**.
3. On Debian laptop: **Use as Display (Receiver)** → wait ~2 seconds for `steamdeck` to appear under **Discovered Hosts** → click **Connect** → enter the 6-digit PIN in the popup modal.
4. While streaming:
   - Double-click video or press **`F11`** for borderless fullscreen.
   - Move mouse to reveal the floating top bar (**Disconnect**, **Fullscreen**, **Fit / Fill / 1:1**, **Live Resolution Switcher**, **Audio Mute & Volume**, **Input Forwarding**, **HUD**).

### B. Over Direct USB-C Networking (Lowest Latency, Zero Wi-Fi Needed)
DeckCast automatically inspects all active IPv4 interfaces and ranks them **`USB-C Net` > `Ethernet` > `Wi-Fi`**. Even while both machines stay on Wi-Fi for internet access, DeckCast automatically selects the shared USB-C subnet, displays a green **`USB-C Net`** badge on the Host card, and routes all video & audio over the cable at **< 1 ms RTT**.

#### Option 1 — Direct USB-C to USB-C Data Cable (Zero Adapters)
The Steam Deck OLED supports **USB Dual-Role Device (DRD)** mode so it can expose a high-speed USB network interface (`usb0`) directly to your laptop:

1. **One-time Steam Deck BIOS toggle:**
   - Power off Steam Deck → hold **Volume Up (`+`) + Power** → **Setup Utility → Advanced → USB Configuration → USB Dual Role Device** → change `XHCI` to **`DRD`** → **Exit & Save**.
   *(Normal USB hubs/drives keep working — DRD simply lets the Deck act as a USB device when connected to a PC.)*
2. **Connect a USB-C to USB-C data cable** between your Steam Deck and Debian laptop (USB 3.x recommended for 1–5 Gbps; even a USB 2.0 data cable provides ~300 Mbps).
3. **Enable USB-C Ethernet on Steam Deck** (RAM-only kernel module — does **not** touch the read-only SteamOS rootfs; resets cleanly on reboot):
   - Either run our helper script (uses high-speed USB 3.x CDC-NCM with `g_ether` fallback):
     ```bash
     bash packaging/steamos/enable-usbc-net.sh
     ```
   - Or load `g_ether` manually in Konsole:
     ```bash
     sudo modprobe g_ether
     ```
4. **Enable IPv4 sharing on your Debian laptop (one-time):**
   - GUI: **Settings → Network → USB Ethernet → IPv4 → Shared to other computers** → Apply.
   - Or CLI (replace `usb0` with the interface name shown by `ip -brief link`):
     ```bash
     nmcli connection add type ethernet \
       ifname usb0 con-name deck-usbc \
       ipv4.method shared
     nmcli connection up deck-usbc
     ```
5. Open **DeckCast** on both machines — your Steam Deck appears with a green **`USB-C Net`** badge (`10.42.0.x`) automatically!

#### Option 2 — Plug-and-Play Zero-BIOS Way (USB-C Dock / Ethernet Adapter)
If you prefer zero BIOS changes and zero Steam Deck commands:
1. Connect an Ethernet cable directly between your Steam Deck's USB-C dock/Ethernet dongle and your Debian laptop's Ethernet port.
2. On Debian, set that Wired connection's IPv4 method to **Shared to other computers**.
3. Open **DeckCast** on both machines — it automatically prefers the gigabit wired link over Wi-Fi.

### C. Headless CLI Verification & Benchmark
```bash
# Inspect VA-API, PipeWire, audio, and network interfaces
deckcast-cli --diagnostics

# Terminal 1: Start Host with synthetic test pattern
deckcast-cli --host --pin 123456 --test-pattern

# Terminal 2: Connect Receiver for 5s and measure FPS/latency/bitrate
deckcast-cli --receiver 127.0.0.1:54717 \
  --pin 123456 --preset gaming --duration-secs 5
```

---

## 5. Building & Packaging From Source

### Prerequisites (Debian / Ubuntu)
```bash
sudo apt install build-essential pkg-config dpkg-dev ffmpeg \
  libx11-dev libgl-dev
```
Rust toolchain `1.85+` (`rustc` / `cargo`).

```bash
# Run all unit & live hardware loopback integration tests
cargo test --workspace

# Build optimized release binaries
cargo build --release --workspace

# Build Debian .deb -> dist/deckcast_<ver>_amd64.deb
bash packaging/deb/build-deb.sh

# Build SteamOS / Linux AppImage -> dist/DeckCast-<ver>-x86_64.AppImage
bash packaging/appimage/build-appimage.sh
```

Pushing a version tag (`git tag v0.1.4 && git push origin v0.1.4`) triggers [`.github/workflows/release.yml`](.github/workflows/release.yml) to build and publish Linux (`.deb`, `.AppImage`), Windows (`.exe`, `.zip`), and macOS (`.dmg`) release artifacts.

---

## 6. Network Ports & Troubleshooting

### Ports Used
| Port | Protocol | Purpose |
|---|---|---|
| `5353` | UDP | mDNS zero-config discovery (`_deckcast._tcp.local.`) |
| `54717` | TCP | Control plane, PIN pairing, input forwarding, RTT ping *(auto-falls back if busy)* |
| `54718` | UDP | Low-latency H.264/HEVC video stream |
| `54719` | TCP | Jitter-free 128 kbps low-delay Opus audio stream |

On Debian with `ufw`:
```bash
sudo ufw allow 54717/tcp
sudo ufw allow 54718/udp
sudo ufw allow 54719/tcp
```

| Symptom | Fix |
|---|---|
| **Device doesn't appear in mDNS list** | Allow `5353/udp` and `54717/tcp` in firewall, or connect directly via **Manual Connect** (`<IP>:54717`) or **QR Code**. |
| **Diagnostics shows Software fallback instead of VA-API** | Run `vainfo` to verify GPU drivers. On Debian: `sudo apt install mesa-va-drivers intel-media-va-driver && sudo usermod -aG render,video $USER` then re-login. |
| **Wayland ScreenCast prompt doesn't appear** | Ensure `xdg-desktop-portal`, `pipewire`, and `gstreamer1.0-pipewire` are running. To force X11/XWayland capture: `DECKCAST_FORCE_X11=1 deckcast`. |
| **Remote mouse/keyboard forwarding inactive on Host** | Enable **Allow Receiver to control Host mouse & keyboard** on Host and grant `/dev/uinput` access on Debian: `sudo usermod -aG input $USER` and add udev rule `KERNEL=="uinput", MODE="0660", GROUP="input"`. |
| **Extended Mode falls back to Mirror Mode** | SteamOS Gaming Mode (`gamescope`) supports one compositor surface; switch to SteamOS Desktop Mode (KDE Plasma) for an Extended Second Monitor. |
