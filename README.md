# AirBridge

**Native AirDrop-compatible receiver and sender for Linux**, crafted for **CachyOS / Arch Linux** and **KDE Plasma 6 (Wayland)**.

Send photos, videos, HEIC/HEIF images, Live Photos, PDFs, documents, archives, audio, and links directly between your iPhone/iPad/Mac and Linux laptop using Apple's native AirDrop sharing menu — no iOS app, no Apple ID, and no cloud servers required.

---

## Features

- **Genuine Native AirDrop Protocol (Rust)**
  - Pure-Rust **AWDL** (Apple Wireless Direct Link) state machine creating `awdl0` (IPv6 link-local)
  - **Shared Wi-Fi Mode** on compatible chipsets (including Realtek RTL8852BE on channel 6, 44, or 149): **keeps your internet connection alive** with zero Wi-Fi drop
  - **Explicit-Permission Borrow Mode**: on non-AWDL router channels, temporarily holds channel 44/149/6 using native `nl80211` hidden P2P-GO (no `hostapd` required) and fail-safe restores Wi-Fi on exit, crash, or `airbridge-cli recover`
  - **Secondary USB Wi-Fi Adapter** support so built-in Wi-Fi stays completely untouched
  - **Bluetooth Low Energy (BlueZ D-Bus)**: wakes idle iPhones when sending, plus event-driven passive BLE background listener
  - **Modern iOS Format Support**: `application/x-dvzip` & gzip CPIO, Version 3 `ReceiverMediaCapabilities` preserving original HEIC/HEIF/HEVC/Live Photo quality, multi-file transfers, and streaming files above 4 GB (up to 8 GiB per file ODC CPIO limit)
- **Liquid Glass Native Desktop Interface (Iced 0.14)**
  - Dark mode by default + Light mode support
  - Translucent frosted glass surfaces with KDE KWin Wayland backdrop blur and graceful fallback
  - Smooth animated discovery radar (zero animation ticks when idle)
  - Native KDE Plasma StatusNotifierItem system tray (`ksni`, pure Rust D-Bus)
  - Native KDE desktop notifications with interactive **Accept / Decline** actions
  - **KDE Dolphin** context menu entry: **Send with AirBridge**
  - Window drag-and-drop & native KDE Portal file picker
- **Security by Design**
  - GUI, mDNS, TLS, and archive extraction **never run as root**
  - Minimal privileged helper (`airbridge-helper`) authorized on-demand via **Polkit (`pkexec`)**, automatically tearing down on parent exit/crash via stdin-EOF + recovery journal
  - Confirmation required for incoming transfers by default
  - Hardened streaming extraction: rejects path traversal (`..`, absolute paths), symlinks/hardlinks, bidi filename spoofing, and unannounced files; never overwrites existing files (`photo (1).heic`); verifies free disk space; never auto-executes received files
  - Zero telemetry, zero external servers
- **Integrated Hardware Diagnostics & Separate Local Wi-Fi Fallback**
  - Live detection of Wi-Fi chipset, driver, channels, Bluetooth LE, kernel `/dev/net/tun` status, UFW rules, and honest compatibility states (never claims *Fully compatible* until verified by a real transfer)
  - Clearly separated, opt-in **Local Wi-Fi Fallback (Safari + QR Code)** that binds zero ports unless explicitly started

---

## Architecture

| Crate | Purpose |
|---|---|
| `crates/owly-awdl` | Pure-Rust sans-IO AWDL state machine & Tokio driver (MIT, adapted from `t4t5/owly`) |
| `crates/owly-airdrop` | Pure-Rust AirDrop protocol (mDNS, TLS, `/Discover`, `/Ask`, `/Upload`, `dvzip`/CPIO) enhanced with real-time RX progress, cancellation, disk-space checks, and Version 3 HEIC/HEVC capabilities |
| `crates/owly-radio` | Pure-Rust Linux `nl80211`/rtnetlink radio manager with Shared mode, crash-recovery journal, and native `P2P-GO` Borrow mode (adapted from `t4t5/owly` + `TurcanS/samara`) |
| `crates/airbridge-core` | Engine actor, TOML config, SQLite history, BlueZ BLE watcher/advertiser, hardware diagnostics, KDE notifications, optional Safari/QR fallback |
| `crates/airbridge-helper` | Minimal Polkit-authorized privileged helper (only manages `awdl0` & Wi-Fi restore) |
| `crates/airbridge-cli` | CLI (`doctor`, `receive`, `find`, `send`, `listen`, `recover`, `fallback`) |
| `crates/airbridge-gui` | Native Iced 0.14 Liquid Glass GUI (`airbridge`), KDE tray (`ksni`), single-instance IPC |

---

## Quick Start (Arch Linux / CachyOS)

### Build from source
```bash
cargo build --release -p airbridge-gui -p airbridge-cli -p airbridge-helper
```

### Install via script
```bash
chmod +x packaging/install.sh packaging/uninstall.sh
./packaging/install.sh
```

### Or build an Arch / CachyOS package (`PKGBUILD`)
```bash
cd packaging && makepkg -si
```

### Optional background tray service
```bash
systemctl --user enable --now airbridge.service
```

---

## Receiving Files from iPhone

1. Launch **AirBridge** (or click the KDE Plasma tray icon -> **Enable AirBridge** / **Enable receiving for 10 minutes**).
2. On your iPhone, ensure **Settings -> General -> AirDrop** is set to **Everyone for 10 Minutes** (open mode requires no Apple ID).
3. Open **Photos** (or Files / Safari), select one or multiple items, tap **Share -> AirDrop**.
4. Select your laptop (e.g. **Lenovo LOQ**).
5. Click **Accept** in AirBridge or the KDE Plasma notification.
6. Files are saved to `~/Downloads/AirBridge/` at original quality.

## Sending Files to iPhone

1. Drag and drop files into AirBridge, click **Send Files**, or right-click files in **KDE Dolphin -> Send with AirBridge**.
2. Keep your iPhone unlocked with its share sheet **closed** and AirDrop set to **Everyone for 10 Minutes**.
3. AirBridge wakes the iPhone via BLE and displays it under **Nearby Apple Devices** — click **Send**.

---

## Firewall Note (UFW)

If UFW is enabled on CachyOS/Arch, allow AirDrop strictly on the `awdl0` virtual interface only:

```bash
sudo ufw allow in on awdl0 proto udp to any port 5353 comment "AirBridge mDNS on AWDL"
sudo ufw allow in on awdl0 proto tcp to any port 8770:8771 comment "AirBridge HTTPS on AWDL"
```

---

## Measured Performance (Lenovo LOQ, CachyOS, KDE Plasma 6 Wayland)

| Metric | Measured Release Build |
|---|---|
| Minimized KDE tray daemon (`airbridge --minimized`) | **16.1 MiB VmRSS** (12.7 MiB PSS), **0.00% idle CPU** |
| Open Liquid Glass window (idle) | **27.3 MiB VmRSS** (21.0 MiB PSS), **0.00% idle CPU** |
| Daemon startup (IPC socket ready) | **50.7 ms** |
| Single-instance handoff (Dolphin / re-launch) | **4.5 ms** |
| Binary sizes (stripped release, LTO) | `airbridge` 17 MB, `airbridge-cli` 7.1 MB, `airbridge-helper` 2.7 MB |

---

## Documentation

- [Hardware Compatibility & USB Adapter Guide](docs/HARDWARE.md)
- [Troubleshooting Guide](docs/TROUBLESHOOTING.md)
- [Engineering Handoff Log](HANDOFF.md)

## License & Credits

Licensed under **GNU GPL v3.0 or later** (`LICENSE`).
See [`NOTICE`](NOTICE) for full attributions to `TurcanS/samara` (GPL-3.0-or-later), `t4t5/owly` (MIT), SEEMOO Lab (`owl` / `opendrop`), and `jedbillyb/airdrop-mt7921`.
