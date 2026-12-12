#!/usr/bin/env bash
# Enables Ethernet-over-USB-C networking on Steam Deck (SteamOS) using RAM-only kernel modules.
# NEVER modifies the read-only SteamOS root filesystem (resets cleanly on reboot).
#
# Prerequisite (one-time BIOS toggle on Steam Deck):
#   Power off -> Hold Volume Up (+) + Power -> Setup Utility -> Advanced ->
#   USB Configuration -> USB Dual Role Device -> change XHCI to DRD -> Exit & Save.
set -euo pipefail

if [[ "${EUID}" -ne 0 ]]; then
  echo "Re-running with sudo to load USB Ethernet gadget kernel module in RAM..."
  exec sudo "$0" "$@"
fi

if [[ "${1:-}" == "--disable" ]]; then
  if [[ -d /sys/kernel/config/usb_gadget/deckcast ]]; then
    echo "" > /sys/kernel/config/usb_gadget/deckcast/UDC 2>/dev/null || true
    rm -f /sys/kernel/config/usb_gadget/deckcast/configs/c.1/ncm.usb0 2>/dev/null || true
    rmdir /sys/kernel/config/usb_gadget/deckcast/configs/c.1/strings/0x409 2>/dev/null || true
    rmdir /sys/kernel/config/usb_gadget/deckcast/configs/c.1 2>/dev/null || true
    rmdir /sys/kernel/config/usb_gadget/deckcast/functions/ncm.usb0 2>/dev/null || true
    rmdir /sys/kernel/config/usb_gadget/deckcast/strings/0x409 2>/dev/null || true
    rmdir /sys/kernel/config/usb_gadget/deckcast 2>/dev/null || true
  fi
  modprobe -r g_ether 2>/dev/null || true
  echo "USB-C Ethernet gadget disabled."
  exit 0
fi

# Prefer modern high-speed USB 3.x CDC-NCM via configfs if UDC is available; fall back to g_ether.
UDC="$(ls /sys/class/udc 2>/dev/null | head -n 1 || true)"
if [[ -z "$UDC" ]]; then
  echo "ERROR: No USB Device Controller (/sys/class/udc) found."
  echo "Make sure Steam Deck BIOS -> Advanced -> USB Configuration -> USB Dual Role Device is set to DRD."
  exit 1
fi

if modprobe libcomposite 2>/dev/null && [[ -d /sys/kernel/config/usb_gadget ]]; then
  G="/sys/kernel/config/usb_gadget/deckcast"
  if [[ ! -d "$G" ]]; then
    mkdir -p "$G"
    echo 0x1d6b > "$G/idVendor"
    echo 0x0104 > "$G/idProduct"
    echo 0x0100 > "$G/bcdDevice"
    echo 0x0200 > "$G/bcdUSB"
    mkdir -p "$G/strings/0x409"
    echo "deckcast001" > "$G/strings/0x409/serialnumber"
    echo "DeckCast" > "$G/strings/0x409/manufacturer"
    echo "DeckCast USB-C Display Network" > "$G/strings/0x409/product"
    mkdir -p "$G/configs/c.1/strings/0x409"
    echo "CDC-NCM Network" > "$G/configs/c.1/strings/0x409/configuration"
    mkdir -p "$G/functions/ncm.usb0"
    ln -sf "$G/functions/ncm.usb0" "$G/configs/c.1/"
  fi
  echo "$UDC" > "$G/UDC"
  echo "==> Enabled high-speed USB-C CDC-NCM Ethernet gadget on UDC: $UDC"
else
  modprobe g_ether
  echo "==> Enabled USB-C Ethernet gadget via g_ether"
fi

sleep 1
echo "==> Active USB network interfaces:"
ip -brief addr show | grep -E 'usb|enp.*u' || ip -brief addr show
echo ""
echo "Next on Debian laptop: Network Settings -> USB Ethernet -> IPv4 -> Shared to other computers."
echo "DeckCast will automatically pick the USB-C Net interface over Wi-Fi!"
