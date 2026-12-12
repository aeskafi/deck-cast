# DeckCast — Low-Latency Multi-Platform Network External Display

Turn any laptop or desktop (built first for **Debian Linux** and **Steam Deck OLED running SteamOS**) into a low-latency wireless or wired USB-C external display — either **Mirroring** the Host or acting as an **Extended Second Monitor**.

- **Unified App:** Every installation can act as **Host (Share Screen)** or **Display (Receiver)** with a single mode toggle.
- **SteamOS Safe:** Runs 100% in user-space under `/home/deck/` — **never** requires `steamos-readonly disable` or `pacman`.
- **Hardware Accelerated First:** Automatically probes **VA-API** (Steam Deck AMD APU + Intel/AMD laptops), **NVENC/NVDEC**, **VideoToolbox**, and **D3D11VA/MF**, falling back gracefully to ultrafast zerolatency software H.264/HEVC.
- **Native GPU Viewport + HUD:** Hardware-decoded video renders straight to an OpenGL texture with an auto-hiding floating toolbar (`Disconnect`, `Fullscreen F11`, `Fit / Fill / 1:1`, `Audio Mute & Volume`, `Remote Mouse/Keyboard Input`, `Performance HUD`).
- **Steam Deck Ergonomics:** Dark-mode-first (with Light toggle), readable at `1280×800`, with native gamepad (`D-pad`, `A/B/X/Y`, `LB/RB`), keyboard, and touch support.

See [ARCHITECTURE.md](ARCHITECTURE.md) for module details and extension traits.

---

## 1. Quickstart (3-Click Flow)

1. Open **DeckCast** on both machines.
2. On the **Steam Deck** (or Host), select **Share Screen (Host)** → click **Start Sharing Screen** (note the 6-digit PIN or click **Show QR Code**).
3. On your **Debian Laptop** (or Receiver), select **Use as Display (Receiver)** → click **Connect** next to the auto-discovered device (enter the 6-digit PIN if enabled) → streaming begins immediately!

---

## 2. Installing on Steam Deck OLED (SteamOS)

> Zero root access required. Everything stays in `/home/deck/Applications/DeckCast` and persists across SteamOS updates.

1. Switch to **Desktop Mode** on your Steam Deck and copy `DeckCast-0.1.0-x86_64.AppImage` and `packaging/steamos/` to `/home/deck/Downloads/`.
2. Run the user-space installer:
   ```bash
   chmod +x packaging/steamos/install-steamos.sh
   bash packaging/steamos/install-steamos.sh dist/DeckCast-0.1.0-x86_64.AppImage
   ```
3. This creates:
   - `/home/deck/Applications/DeckCast/DeckCast.AppImage`
   - A Desktop shortcut (`~/Desktop/DeckCast.desktop`)
   - A **Non-Steam Game** entry in Steam so you can launch DeckCast directly in **Gaming Mode (`gamescope`)**!
   - *(Manual fallback for Gaming Mode)*: In Steam Desktop Mode → **Games → Add a Non-Steam Game to My Library → Browse → `/home/deck/Applications/DeckCast/DeckCast.AppImage`**.

### Gaming Mode vs. Desktop Mode Notes
- **Gaming Mode (`gamescope`):** Supports Mirror Mode with gamepad controls (`LB/RB` switch Host/Receiver, `A` start/connect, `B` disconnect/back, `X` fullscreen, `Y` toggle HUD). Requesting Extended Mode cleanly degrades to Mirror Mode with an in-UI notice.
- **Desktop Mode (KDE Plasma):** Supports both **Mirror Mode** and **Extended Second Display** (via KWin virtual output) plus optional remote keyboard & mouse control from your Debian laptop.

---

## 3. Installing on Debian Linux (Lenovo Laptop)

### Option A — Installable `.deb` Package (Recommended)
```bash
sudo apt install ./dist/deckcast_0.1.0_amd64.deb
```
*(Optional for best Intel/AMD VA-API hardware decode & PipeWire audio)*:
```bash
sudo apt install mesa-va-drivers intel-media-va-driver vainfo pipewire-audio
```

### Option B — Portable AppImage
```bash
chmod +x dist/DeckCast-0.1.0-x86_64.AppImage
./dist/DeckCast-0.1.0-x86_64.AppImage
```

---

## 4. Testing Guide: Steam Deck OLED ↔ Debian Laptop

### A. Over 5 GHz / Wi-Fi 6 (Zero-Config)
1. Ensure both devices are on the same local Wi-Fi network (avoid guest/AP-isolated SSIDs).
2. On Steam Deck: open **DeckCast** → **Share Screen (Host)** → **Start Sharing Screen**.
3. On Debian laptop: open **DeckCast** → **Use as Display (Receiver)** → wait 1–2 seconds for `steamdeck` to appear under **Discovered Hosts (mDNS)** → enter the 6-digit PIN → click **Connect**.
4. Choose **Gaming (Ultra-Low Latency)** for 60/90 FPS games or **Desktop / Coding (Sharp Text)** + **1:1** scaling for crisp text.

### B. Over Direct USB-C Networking (Lowest Latency, Zero Wi-Fi Needed)
DeckCast automatically ranks USB-C network interfaces (`usb0`, `enp*u*`) ahead of Ethernet and Wi-Fi when both devices advertise multiple IPs.

1. Connect a USB-C data cable between the Steam Deck OLED and Debian laptop (or via a USB-C Ethernet adapter / Linux USB gadget `g_ether` / NetworkManager Shared Link):
   - On the Debian laptop (NetworkManager): open **Settings → Network → Wired/USB Ethernet → IPv4 → Shared to other computers** (assigns `10.42.0.1/24` on Debian and `10.42.0.x` to Steam Deck automatically via DHCP).
2. Open DeckCast on both devices: the device card will automatically display a green **`USB-C Net`** badge and route TCP control + UDP video/audio over the direct cable!

### C. Headless CLI Verification & Loopback Benchmark
Verify streaming, hardware acceleration, and latency independently of the GUI:
```bash
# 1. Inspect hardware VA-API, PipeWire, audio, and network interfaces
deckcast-cli --diagnostics

# 2. Terminal 1: Start Host with deterministic synthetic test pattern
deckcast-cli --host --pin 123456 --test-pattern

# 3. Terminal 2: Connect Receiver for 5 seconds and print real-time FPS/latency/bitrate
deckcast-cli --receiver 127.0.0.1:54717 --pin 123456 --preset gaming --duration-secs 5
```

---

## 5. Building & Packaging From Source

### Prerequisites (Debian / Ubuntu)
```bash
sudo apt install build-essential pkg-config dpkg-dev ffmpeg libx11-dev libgl-dev
```
Rust toolchain (`1.85+`): `rustup` or distro `rustc`/`cargo`.

### Build, Test & Package Locally
```bash
# Run all unit + live hardware loopback integration tests
cargo test --workspace

# Build optimized release binaries
cargo build --release --workspace

# Build Debian .deb package -> dist/deckcast_0.1.0_amd64.deb
bash packaging/deb/build-deb.sh

# Build SteamOS / Linux AppImage & portable tarball -> dist/DeckCast-0.1.0-x86_64.AppImage
bash packaging/appimage/build-appimage.sh
```

Tagging a release (`git tag v0.1.0 && git push origin v0.1.0`) triggers [`.github/workflows/release.yml`](.github/workflows/release.yml) to build and publish `.deb`, `.AppImage`, Windows `.exe`/`.zip`, and macOS `.dmg` artifacts automatically.

---

## 6. Troubleshooting

| Symptom | Fix |
|---|---|
| **Device doesn't appear in mDNS list** | Allow ports in firewall (`ufw` / `firewalld`): `5353/udp` (mDNS), `54717/tcp` (Control), `54718:54719/udp` (Video & Audio). You can always connect directly via **Manual Connect** (`<IP>:54717`) or **QR Code**. |
| **Diagnostics shows Software fallback instead of VA-API** | Run `vainfo` to verify your GPU driver. On Debian: `sudo apt install mesa-va-drivers intel-media-va-driver && sudo usermod -aG render,video $USER` then re-login. DeckCast automatically detects CQP-only vs CBR/VBR VA-API drivers. |
| **Wayland screen capture prompt doesn't appear** | Ensure `xdg-desktop-portal` + `xdg-desktop-portal-kde` (or `-gtk`) and `pipewire` are running, and `gstreamer1.0-pipewire` is installed. To force XWayland/X11 capture, launch with `DECKCAST_FORCE_X11=1 deckcast`. |
| **Remote mouse/keyboard forwarding inactive on Host** | Enable **Allow Receiver to control Host mouse & keyboard** on Host and grant `/dev/uinput` access on Debian: `sudo usermod -aG input $USER` and `echo 'KERNEL=="uinput", MODE="0660", GROUP="input"' \| sudo tee /etc/udev/rules.d/99-deckcast-uinput.rules && sudo udevadm control --reload-rules`. |
| **Extended Mode falls back to Mirror Mode** | SteamOS Gaming Mode (`gamescope`) supports one compositor display surface; switch to SteamOS Desktop Mode (KDE Plasma) for an Extended Second Monitor. |
