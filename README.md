<div align="center">
  <img src="assets/icons/airbridge.svg" width="104" height="104" alt="AirBridge Icon" />
  <h1>AirBridge</h1>
  <p><strong>Native AirDrop-compatible receiver and sender for Linux</strong>, built in Rust for <strong>CachyOS / Arch Linux</strong> and <strong>KDE Plasma 6 (Wayland)</strong>.</p>
</div>

Send photos, videos, HEIC/HEIF images, Live Photos, PDFs, documents, ZIP archives, audio files, and URLs directly between your iPhone/iPad/Mac and Linux laptop using Apple's native AirDrop sharing menu — **no iOS app, no Apple ID, and no cloud servers required**.

---

## Highlights

- **Genuine Native AirDrop Interoperability (100% Pure Rust)**
  - Pure-Rust **AWDL** (Apple Wireless Direct Link) state machine managing `awdl0` (IPv6 link-local)
  - **Shared Wi-Fi Mode** on compatible chipsets (verified on Realtek RTL8852BE / stock `rtw89_8852be` on channels 6, 44, and 149): **keeps your active internet connection alive** with zero Wi-Fi interruption
  - **Explicit-Permission Borrow Mode**: on non-AWDL router channels, temporarily holds channel 44/149/6 using a native `nl80211` hidden `P2P-GO` (no `hostapd` required), registers AWDL peers via `NL80211_CMD_NEW_STATION` for full `rtw89` throughput, and fail-safe restores Wi-Fi on exit, crash, or `airbridge-cli recover`
  - **Secondary USB Wi-Fi Adapter Support**: automatically uses a dedicated second radio (`wlan1`) when present so built-in Wi-Fi remains untouched
  - **Bluetooth Low Energy (BlueZ D-Bus)**: wakes idle Apple devices when sending, plus an event-driven passive BLE background listener
  - **Modern iOS Transfer Support**: `application/x-dvzip` & gzip CPIO archives, Version 3 `ReceiverMediaCapabilities` preserving original HEIC/HEIF/HEVC/Live Photo quality, multi-file batches, URL transfers, and streaming large files above 4 GB (up to the 8 GiB per-file ODC CPIO ceiling)
- **Liquid Glass Native Desktop UI (Iced 0.14)**
  - Dark mode by default + Light mode support
  - Translucent frosted glass surfaces with KDE KWin Wayland backdrop blur and graceful fallback
  - Smooth animated discovery radar (zero animation ticks when idle or off the Home tab)
  - Native KDE Plasma StatusNotifierItem system tray (`ksni`, pure-Rust D-Bus)
  - Interactive KDE Plasma desktop notifications with **Accept / Decline** buttons
  - **KDE Dolphin** context menu action: **Send with AirBridge**
  - Drag-and-drop and native KDE Portal file picker
- **Security by Design**
  - GUI, mDNS, TLS, and archive extraction **never run as root**
  - Minimal privileged helper (`airbridge-helper`) authorized via **Polkit (`pkexec`)**, automatically tearing down `awdl0` and restoring Wi-Fi on parent exit/crash via stdin-EOF + `/run/airbridge` recovery journal
  - Confirmation required for incoming transfers by default
  - Hardened streaming CPIO extractor: blocks path traversal (`..`, absolute paths), symlinks/hardlinks, bidirectional filename spoofing, and unannounced files; never overwrites existing files (`photo (1).heic`); checks free disk space; never auto-executes received files
  - Zero telemetry, zero external servers, zero stored Apple credentials
- **Integrated Hardware Diagnostics & Separate Local Wi-Fi Fallback**
  - Live inspection of Wi-Fi chipset, driver, active channel, on-air monitor injection reflection, Bluetooth LE capabilities, `/dev/net/tun` status, and UFW rules with honest compatibility classification
  - Clearly separated, opt-in **Local Wi-Fi Fallback (Safari + QR Code)** that binds zero ports unless explicitly started by the user

---

## Installation

### Option 1: Prebuilt Linux x86_64 Release Tarball

Download `airbridge-0.1.0-linux-x86_64.tar.gz` from [GitHub Releases](https://github.com/omnizito/airbridge/releases):

```bash
tar -xzf airbridge-0.1.0-linux-x86_64.tar.gz
cd airbridge-0.1.0-linux-x86_64
./packaging/install.sh
```

### Option 2: Arch Linux / CachyOS Package (`PKGBUILD`)

```bash
git clone https://github.com/omnizito/airbridge.git
cd airbridge/packaging
makepkg -si
```

### Option 3: Build & Install from Source

```bash
git clone https://github.com/omnizito/airbridge.git
cd airbridge
cargo build --release -p airbridge-gui -p airbridge-cli -p airbridge-helper
./packaging/install.sh --skip-build
```

### Optional Packages (Arch Linux / CachyOS)

To open received `.heic` / `.heif` photos natively in KDE **Gwenview** and preview thumbnails in **Dolphin**:

```bash
sudo pacman -S libheif
```

### Optional Background System Tray Service

```bash
systemctl --user enable --now airbridge.service
```

### Uninstall

```bash
./packaging/uninstall.sh
```

---

## Usage

### Receiving Files from iPhone / iPad / Mac

1. Launch **AirBridge** (or click the KDE system tray icon → **Enable AirBridge** / **Enable receiving for 10 minutes**).
2. On your iPhone, ensure **Settings → General → AirDrop** is set to **Everyone for 10 Minutes** (open mode requires no Apple ID).
3. Open **Photos** (or Files / Safari), select one or multiple items, and tap **Share → AirDrop**.
4. Tap your Linux laptop (advertised under your configured device name, e.g., **Lenovo LOQ**).
5. Click **Accept** in AirBridge or in the KDE desktop notification.
6. Files are saved to `~/Downloads/AirBridge/` preserving original quality and filenames.

### Sending Files from Linux to iPhone

1. Drag and drop files onto the AirBridge window, click **Send Files**, or right-click files in **KDE Dolphin → Send with AirBridge**.
2. Keep your iPhone unlocked on the Home screen (share sheet closed) with AirDrop set to **Everyone for 10 Minutes**.
3. AirBridge sends a BLE AirDrop wake advertisement, discovers nearby Apple devices over AWDL + mDNS, and lists them under **Nearby Apple Devices** — click **Send**.

### Command-Line Interface (`airbridge-cli`)

```bash
airbridge-cli doctor               # Run read-only hardware & network diagnostics
airbridge-cli receive              # Receive AirDrop transfers in the terminal
airbridge-cli find                 # Discover nearby Apple AirDrop devices
airbridge-cli send <peer> <file>   # Send files or URLs to a discovered peer
airbridge-cli listen               # Passive event-driven BLE AirDrop listener
airbridge-cli recover              # Undo crashed radio state & restore Wi-Fi
airbridge-cli fallback             # Run separate Local Wi-Fi (Safari + QR) mode
```

---

## Firewall Configuration (UFW)

If UFW is enabled, allow AirDrop traffic **strictly on the virtual `awdl0` interface only** (leaving `wlan0` firewall policy unchanged):

```bash
sudo ufw allow in on awdl0 proto udp to any port 5353 comment "AirBridge mDNS on AWDL"
sudo ufw allow in on awdl0 proto tcp to any port 8770:8771 comment "AirBridge HTTPS on AWDL"
```

---

## Architecture

| Crate | Responsibility |
|---|---|
| `crates/owly-awdl` | Pure-Rust sans-IO AWDL 802.11 action/data state machine & Tokio driver (MIT, adapted from `t4t5/owly`) |
| `crates/owly-airdrop` | Pure-Rust AirDrop protocol (mDNS/DNS-SD, TLS, `/Discover`, `/Ask`, `/Upload`, `dvzip`/CPIO) with real-time progress, cancellation, disk-space checks, and Version 3 HEIC/HEVC media capabilities |
| `crates/owly-radio` | Pure-Rust Linux `nl80211`/rtnetlink radio setup with Shared mode, on-air injection reflection probe, crash-recovery journal, and native `P2P-GO` + `NEW_STATION` Borrow mode (adapted from `t4t5/owly` + `TurcanS/samara`) |
| `crates/airbridge-core` | Async engine actor, TOML config, SQLite transfer history, BlueZ BLE scanner/advertiser, hardware diagnostics, KDE D-Bus notifications, optional Safari/QR fallback |
| `crates/airbridge-helper` | Minimal Polkit-authorized privileged helper (only manages `awdl0` & fail-safe Wi-Fi restoration) |
| `crates/airbridge-cli` | Diagnostic, transfer, and recovery CLI (`airbridge-cli`) |
| `crates/airbridge-gui` | Native Iced 0.14 Liquid Glass desktop app (`airbridge`), KDE tray (`ksni`), single-instance Unix socket IPC |

---

## Verified Hardware & Measured Performance

Verified end-to-end native AirDrop transfer (`iPhone 13 mini` → `Lenovo LOQ`, original `.HEIC` photo over `awdl0` in **Shared Wi-Fi mode** while keeping active Wi-Fi connected):

| Metric | Measured Release Build (Lenovo LOQ, CachyOS, Kernel 7.3.9, KDE Plasma 6 Wayland) |
|---|---|
| Wi-Fi & Bluetooth hardware | Realtek RTL8852BE (`10ec:b852`, stock `rtw89_8852be`) + Realtek BT 5.2 (`0bda:4853`, BlueZ 5.88) |
| Minimized KDE tray daemon (`airbridge --minimized`) | **16.1 MiB VmRSS** (12.7 MiB PSS), **0.00% idle CPU** |
| Open Liquid Glass window (idle) | **27.3 MiB VmRSS** (21.0 MiB PSS), **0.00% idle CPU** |
| Daemon startup (IPC socket ready) | **50.7 ms** |
| Single-instance handoff (Dolphin / re-launch) | **4.5 ms** |
| Binary sizes (stripped release, thin LTO) | `airbridge` 17 MB, `airbridge-cli` 7.1 MB, `airbridge-helper` 2.8 MB |

---

## Documentation

- [Hardware Compatibility & USB Adapter Guide](docs/HARDWARE.md)
- [Troubleshooting Guide](docs/TROUBLESHOOTING.md)
- [Engineering Handoff & Architecture Log](HANDOFF.md)

## License & Credits

Licensed under **GNU General Public License v3.0 or later** ([`LICENSE`](LICENSE)).
See [`NOTICE`](NOTICE) for full attributions to [`t4t5/owly`](https://github.com/t4t5/owly) (MIT), [`TurcanS/samara`](https://github.com/TurcanS/samara) (GPL-3.0-or-later), SEEMOO Lab ([`owl`](https://github.com/seemoo-lab/owl) / [`opendrop`](https://github.com/seemoo-lab/opendrop)), and [`jedbillyb/airdrop-mt7921`](https://github.com/jedbillyb/airdrop-mt7921).
