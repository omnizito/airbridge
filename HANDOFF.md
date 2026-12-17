# AirBridge — Engineering Handoff & Architecture Log

Last updated: 2026-12-17
Target: Native AirDrop-compatible receiver & sender for Linux (CachyOS / Arch Linux, KDE Plasma 6, Wayland)
License: GPL-3.0-or-later (compatible with `TurcanS/samara` GPL-3.0-or-later and `t4t5/owly` MIT)

---

## 1. Phase 1: Actual System & Hardware Inspection (Verified)

All values below were directly measured on the user's Lenovo LOQ running CachyOS:

| Component | Detected Value | Notes / Compatibility Impact |
|---|---|---|
| **OS / Distro** | CachyOS Linux (`ID_LIKE=arch`, rolling) | KDE Plasma 6.8.4, Wayland (`wayland-1`), `kwin 6.8.4`, `dolphin`, `polkit 128`, `polkit-kde-agent 6.8.4` |
| **Kernel** | `7.3.8-1-cachyos` (running); `7.3.9-1-cachyos` installed in `/lib/modules` | Pending reboot for 7.3.9 modules; `CONFIG_RTW89=m`, `CONFIG_RTW89_8852BE=m`, `CONFIG_MAC80211=m` |
| **CPU / RAM / Disk** | Intel Core i5-13500H (12C/16T), 15 GiB RAM, 366 GiB free on `/home` | Ample resources; target idle RAM < 50 MB |
| **Wi-Fi Chipset** | **Realtek RTL8852BE** PCIe 802.11ax (`10ec:b852`, Lenovo subsys `17aa:4853`) | PCI `09:00.0`, interface `wlan0`, MAC `d0:39:57:30:a2:9f` |
| **Wi-Fi Driver** | Stock **`rtw89_8852be`** | **Works out-of-the-box without kernel patches** (stock tested on 7.2.9 & 7.3.5!) |
| **Wi-Fi Modes (`iw list`)** | `managed`, `AP`, `AP/VLAN`, `monitor`, `P2P-client`, `P2P-GO` | `monitor` is listed under `software interface modes (can always be added)`. No `NL80211_FEATURE_ACTIVE_MONITOR` advertised. |
| **Interface Combinations** | `#{managed}<=1, #{AP,P2P-client,P2P-GO}<=1, total<=2, #channels<=1` | Also supports `managed + P2P` on up to 2 channels. Supports `POWERED_ADDR_CHANGE` & configuring vdev MAC on create. |
| **Regulatory Domain** | `country PT: DFS-ETSI` | **Channel 6** (2437 MHz, 20 dBm), **Channel 44** (5220 MHz, 23 dBm), and **Channel 149** (5745 MHz, 13 dBm) are ALL enabled and non-DFS! |
| **Current Connection** | `wlan0` connected via NetworkManager to `iPhone de Omnizito` on **Channel 44** (5220 MHz, 80 MHz) | Preserving active Wi-Fi connection is top priority; Shared mode works directly on ch 6/44/149! |
| **Bluetooth Adapter** | **Realtek `0bda:4853`** (`hci0`, `D0:39:57:30:A2:A0`) | Bluetooth 5.2 (`0x0b`), BlueZ `5.88`, `central` + `peripheral`, **16 BLE advertising instances**, `MaxAdvLen: 251`, `HardwareOffload`, `le advertising` supported! |
| **Firewall** | **UFW enabled** (`/etc/ufw/ufw.conf`: `ENABLED=yes`) | **Important:** UFW may drop incoming mDNS (UDP 5353) and AirDrop HTTPS (TCP 8770–8771) on `awdl0` unless interface-scoped `awdl0` rules are added (requires explicit user permission). |
| **Existing Libraries** | `gcc 16.2.1`, `clang 23.1.7`, `cmake 4.5.1`, `pkg-config`, `git`, `libpcap 1.11.1`, `libev 4.33`, `libnl 3.12.0`, `libseccomp 2.6.2`, `openssl 4.1.1` + `openssl-3 3.5.10`, `bluez 5.88`, `avahi 0.9rc5`, `polkit 128`, `sqlite 3.55.0`, `libcanberra`, `libxkbcommon`, `mesa`, `wayland` | Ready for Rust, Iced, BlueZ D-Bus, NetworkManager D-Bus, Polkit, and optional OWL C build. |
| **Missing Dependencies** | **`rustc` / `cargo` (Rust toolchain)**, `hostapd` (optional, only for hidden AP exclusive/borrow mode if needed), `headroom` (not available) | Must ask user permission before installing Rust toolchain (user-local `rustup` or `pacman -S rust`). |

### Hardware Compatibility Assessment (Pre-Transfer)
- **Classification**: **Additional configuration required** (awaiting Rust toolchain installation and real-device transfer verification; hardware itself is verified compatible in upstream test matrices).
- **Evidence**:
  1. `TurcanS/samara` explicitly validates **Realtek RTL8852BE (`10ec:b852`, stock `rtw89_8852be`, Linux 7.3.5)** against modern iOS (iOS 27.2) at **20.5 MB/s receive (iPhone → Linux)** and **5.5 MB/s send (Linux → iPhone)** without driver patches.
  2. `t4t5/owly` explicitly validates **Realtek RTL8852BE (`10ec:b852`, stock `rtw89_8852be`, CachyOS)** in **✅ Shared mode** (keeping Wi-Fi connected on channel 6, 44, or 149) for both directions!
  3. Bluetooth 5.2 + BlueZ 5.88 supports full BLE advertising (for waking idle iPhones when sending) and passive BLE scanning (for event-driven background listening).

---

## 2. Existing Implementations Research Summary

| Project | Language | License | Modern iOS (18/26/27) | RTL8852BE Support | Coexistence / Shared Wi-Fi | Notes |
|---|---|---|---|---|---|---|
| **`TurcanS/samara`** | Rust + patched C `owl` | GPL-3.0-or-later | **Yes (iOS 26/27, `dvzip`, QU/NSEC mDNS, BLE)** | **Proven: 20.5 MB/s RX, 5.5 MB/s TX (stock `rtw89_8852be`, kernel 7.3)** | `shared` (if active monitor) / `borrow` (pauses Wi-Fi, auto-restores on exit/crash) / `listen` (BLE watch while Wi-Fi stays up) | Clean Rust workspace (`airdrop-proto`, `airdrop-link`, `airdrop-helper`, `airdrop`), seccomp-confined `owl`, Polkit helper with `/run/airdrop-helper.state` crash recovery, `--json` IPC. Actively maintained (2026-12-17). |
| **`t4t5/owly`** | **100% Pure Rust** (`owly-awdl`, `owly-airdrop`, `owly-radio`, `owlyd`) | **MIT** | **Yes (iOS 18/26+)** | **Proven: ✅ Shared mode on CachyOS `rtw89_8852be`** | **Yes! True Shared mode on ch 6/44/149** (injects via monitor iface using STA MAC; connected STA ACKs frames without dropping Wi-Fi!) + Exclusive mode fallback | No C `owl` binary required; sans-IO `owly-awdl` state machine; journaled crash-safe Wi-Fi restore; JSON CLI & crate library APIs. |
| **`seemoo-lab/owl` + `opendrop`** | C + Python | GPL-3.0 | Legacy / broken unpatched on iOS 17–27 | Requires patches | No | Foundational research; lacks `dvzip`, modern mDNS NSEC/QU, BLE wake-up. |
| **`jedbillyb/airdrop-mt7921`** | Shell + patched `owl` + patched Python `opendrop` | GPL-3.0 | iOS 26 (40–67 KB/s) | Targeted at MT7921/MT7922 | Exclusive only | Maintainer no longer uses iPhone; valuable reference for iOS 26 `NSIRD_AirDrop_*` flattening & BLE wake-up. |
| **`ayourtch-llm/opendrop-rs`** (`filin`/`luftlift`) | Pure Rust | GPL-3.0 | iOS 18 RX only | Untested on `rtw89` | Exclusive only | No BLE wake-up (no send to idle iPhone). |

### Recommended Backend Architecture for AirBridge
Combine the strengths of **Samara** (prioritized as requested) and **Owly** behind a clean `airbridge-core` backend trait, while keeping the entire GUI and desktop daemon unprivileged:
1. **AirDrop Protocol & Security Layer (`airbridge-proto` / Samara-derived + Owly compatibility)**:
   - Native Rust AirDrop HTTPS server/client (`/Discover`, `/Ask`, `/Upload`) over IPv6 link-local `awdl0`
   - Modern iOS `application/x-dvzip` (framed zlib blocks) + legacy gzip CPIO support
   - Streaming hardened CPIO extractor: blocks path traversal (`..`, absolute paths), symlinks/hardlinks, unannounced files, auto-flattens `NSIRD_AirDrop_*`, skips `._*` AppleDouble junk unless preserving metadata, enforces disk space & transfer size limits, never overwrites existing files (`name (1).ext`)
   - Full support for photos, videos, HEIC/HEIF, Live Photos (paired HEIC + MOV), PDFs, documents, ZIPs, audio, URLs (safe http/https confirmation only), multi-file batches, and >4 GiB streaming (up to 8 GiB ODC CPIO limit, plus warning/chunk handling)
   - mDNS / DNS-SD `_airdrop._tcp` responder & browser on `awdl0` (QU unicast, NSEC, known-answer suppression)
   - Event-driven BlueZ D-Bus BLE integration (wake-up advertising for sending + passive BLE scanning for zero-poll background listening)
2. **AWDL Radio & Privileged Helper Layer (`airbridge-helper`, launched via Polkit `pkexec`)**:
   - **Shared Mode (First choice when Wi-Fi is on ch 6, 44, or 149)**: Uses pure-Rust AWDL (`owly-awdl` / `owly-radio` Shared strategy) — adds a software monitor interface alongside `wlan0` so **Wi-Fi stays connected with zero internet interruption**!
   - **Borrow / Exclusive Mode (When Wi-Fi is on any non-AWDL channel, with explicit user confirmation)**: Uses Samara's proven RTL8852BE borrow strategy (or Owly Exclusive mode) — records exact NetworkManager connection UUID and interface state in `/run/airbridge-helper.state`, pauses Wi-Fi only for the active AirDrop session, and guarantees fail-safe restoration in `Drop`, signal handlers, and `airbridge recover`!
   - **Secondary USB Wi-Fi Adapter Mode**: Automatically detects any second Wi-Fi PHY (`wlan1`, etc.) so AWDL can run exclusively on the USB dongle while `wlan0` stays untouched on any channel!
3. **Optional Fallback Transfer Mode (Separate Tab / Clearly Labeled)**:
   - Local LAN Safari + QR Code transfer server (disabled by default, started only on explicit user click, clearly labeled *"Local Wi-Fi Fallback (Safari / QR)"* — never conflated with native AirDrop).
4. **Native Desktop Frontend (`airbridge-gui` in Rust + Iced)**:
   - Apple Liquid Glass-inspired dark-first UI (with light theme), Wayland KWin backdrop blur (`transparent: true, blur: true`) with graceful translucent fallback
   - Views: **Home**, **Transfers**, **Diagnostics**, **Settings**, **Fallback (Safari/QR)**
   - KDE Plasma StatusNotifierItem (SNI) system tray via `ksni` (pure Rust D-Bus, zero GTK/Electron overhead), KDE desktop notifications with interactive Accept/Decline actions via `zbus` (`org.freedesktop.Notifications`), KDE Dolphin context menu (`Send with AirBridge`), and optional systemd user service.

---

## 3. Current Progress & Next Actions

- [x] **Phase 1**: Hardware inspection (`RTL8852BE`, `rtw89_8852be`, BT 5.2 BlueZ `5.88`, Kernel `7.3.8-1-cachyos`, `country PT`, `UFW enabled`, `wlan0` on ch 44) & upstream implementation research (`samara`, `owly`, `owl`, `opendrop`, `airdrop-mt7921`, `opendrop-rs`).
- [x] **Prerequisite**: User-local `rustup` installed in `~/.cargo` (`rustc 1.100.1`, `cargo 1.100.1`, `clippy`, `rustfmt`).
- [x] **Phase 2**: Native AirDrop Rust backend (`owly-awdl`, `owly-airdrop`, `owly-radio`, `airbridge-core`, `airbridge-helper`, `airbridge-cli`). All 140+ tests pass; `clippy -D warnings` clean.
- [x] **Phase 3 (Pre-flight & Blocker Identified)**:
  - Added strictly `awdl0`-scoped UFW rules (`5353/udp`, `8770:8771/tcp`) via Polkit with user approval.
  - Verified live Polkit auth + Shared mode `owlymon0` creation on `rtw89_8852be` ch 44 without interrupting `wlan0`, and verified crash-safe rollback journal.
  - **Real hardware blocker found**: CachyOS updated the kernel from `7.3.8-1-cachyos` to `7.3.9-1-cachyos` before reboot, removing `/lib/modules/7.3.8-1-cachyos`; because `CONFIG_TUN=m`, opening `/dev/net/tun` to create `awdl0` returns `ENODEV` until reboot. Added explicit kernel-update/TUN detection to `diagnostics.rs`.
  - **Remaining**: Reboot into `7.3.9-1-cachyos` and complete real iPhone 13 mini receive & send verification before marking `Fully Compatible`.
- [x] **Phase 4**: Built native Iced 0.14 Liquid Glass GUI (`airbridge`) with Dark (default) & Light themes, Wayland KWin blur + graceful fallback, animated vector radar, Home, Transfers, Diagnostics, Separate Local Wi-Fi Fallback (Safari + QR canvas), and Settings. Visually inspected rendered screenshot on KDE Plasma 6 Wayland.
- [x] **Phase 5**: Native KDE Plasma StatusNotifierItem system tray (`ksni 0.3`), interactive KDE D-Bus notifications (`Accept`/`Decline`), single-instance Unix socket IPC (`$XDG_RUNTIME_DIR/airbridge.sock`), KDE Dolphin `"Send with AirBridge"` service menu, and optional `systemd --user` service.
- [x] **Phase 6**: Full AirDrop sending flow (drag & drop, KDE Portal file picker, Dolphin context menu, BLE wake-up advertising, mDNS + `/Discover` peer discovery, multi-file & URL send, real-time progress, cancellation, retry).
- [x] **Phase 7**: Measured release performance on Lenovo LOQ: **16.08 MiB VmRSS (12.72 MiB PSS) minimized tray**, **27.25 MiB VmRSS (21.03 MiB PSS) open window**, **0.00% idle CPU**, **50.7 ms startup**, **4.5 ms IPC handoff** — well below the 50 MB RAM target.
- [x] **Phase 8**: Created Arch/CachyOS `packaging/PKGBUILD`, `packaging/install.sh`, `packaging/uninstall.sh`, Polkit policy, desktop entry, Dolphin menu, SVG icon, systemd user service, `README.md`, `docs/HARDWARE.md`, and `docs/TROUBLESHOOTING.md`.
- [ ] **Final Verification (User Action Required)**: Reboot laptop into kernel `7.3.9-1-cachyos` so `/dev/net/tun` is active, then run a real transfer with iPhone 13 mini (`./target/release/airbridge` or `./target/release/airbridge-cli receive`).

## 4. Known Limitations & Notes

1. **Real Transfer Verification Pending Reboot**: Live AWDL (`awdl0`) requires `/dev/net/tun`, which returned `ENODEV` on the pre-reboot `7.3.8-1-cachyos` kernel because `/lib/modules/7.3.8-1-cachyos` was replaced by `7.3.9-1-cachyos`. AirDrop compatibility is therefore honestly reported as `Additional configuration required` until verified after reboot.
2. **AirDrop "Everyone" Mode Only**: Native Linux interoperability uses Apple's open *"Everyone for 10 Minutes"* mode; *"Contacts Only"* requires Apple-signed identity certificates.
3. **Single-File Size Limit**: AirDrop ODC CPIO format limits individual files to 8 GiB (multi-file batches supported up to configured GiB limit, default 16 GiB).
4. **Personal Hotspot Contention**: If the laptop is tethered to the same iPhone's Personal Hotspot (`iPhone de Omnizito`), iOS may occasionally prioritize hotspot traffic over simultaneous AWDL discovery; testing on a regular Wi-Fi router (ch 6, 44, or 149 for Shared mode) or Borrow mode is recommended if Hotspot interferes.
