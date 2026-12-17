# AirBridge Hardware Compatibility Guide

Native AirDrop on Linux relies on **Apple Wireless Direct Link (AWDL)**, which requires raw 802.11 frame reception and injection over a monitor interface alongside an interface that hardware-ACKs incoming unicast frames from Apple devices.

AirBridge inspects your hardware live (never guessing) in the **Diagnostics** tab or via `airbridge-cli doctor`.

---

## Compatibility States

AirBridge uses strict, evidence-based status classifications:

| State | Meaning |
|---|---|
| **Fully compatible** | Verified through a real end-to-end AirDrop transfer on this machine in Shared or dedicated-USB mode. Never reported without transfer verification. |
| **Partially compatible** | Verified working on this machine, but requires Borrow mode (pauses Wi-Fi during active sessions and restores it on exit). |
| **Additional configuration required** | Hardware is supported upstream, but setup (e.g. UFW `awdl0` rule, reboot after kernel upgrade for `/dev/net/tun`, or real transfer verification) is still needed. |
| **Unsupported hardware** | Wi-Fi driver/firmware cannot create a usable monitor/injection interface for AWDL. Use a compatible USB adapter or Local Wi-Fi Fallback. |
| **Untested** | Chipset is not yet listed in the tested driver table (can be tried via Settings -> *Allow untested Wi-Fi hardware*). |

---

## Realtek RTL8852BE (`rtw89_8852be`, e.g. Lenovo LOQ)

- **Driver**: Stock mainline `rtw89_8852be` — **no driver replacement or kernel patching required**.
- **Shared Mode (Wi-Fi stays connected)**: Supported when connected to an AP on an AWDL social channel (**channel 6, 44, or 149**). Creates a passive monitor interface sharing `wlan0`'s MAC while `wlan0` stays associated and ACKs the iPhone's frames.
- **Borrow Mode (any router channel)**: When your router uses another channel (e.g. 36, 48, 100), AirBridge requests explicit user permission, pauses Wi-Fi cleanly via NetworkManager, starts a hidden `P2P-GO` via native `nl80211` (no `hostapd` required), runs AWDL on channel 44/149/6, and automatically restores Wi-Fi on stop or crash.
- **Bluetooth LE**: Paired Realtek `0bda:4853` (BT 5.2) supports 16 BLE advertising instances and full LE passive scanning via BlueZ.

---

## Other Known Chipsets (Upstream Owly / Samara Matrix)

| Chipset | Driver | Recommended Mode | Notes |
|---|---|---|---|
| Realtek RTL8852BE / AE / CE / 8851BE | `rtw89_*` | **Shared** (ch 6/44/149) or **Borrow** | Works with stock kernel drivers |
| MediaTek MT7925 | `mt7925e` | **Shared** | Wi-Fi stays connected on ch 6/44/149 |
| Intel AX200 / AX201 / AX210 / AX211 / BE200 | `iwlwifi` | **Borrow / Exclusive** (ch 6) | Firmware drops AWDL frames while associated; AX211 `8086:51f0` supports Concurrent mode |
| MediaTek MT7612U (USB) | `mt76x2u` | **Dedicated USB** (ch 149/44/6) | Excellent secondary USB adapter; leaves built-in Wi-Fi untouched |
| Realtek RTL8852BU (USB) | `rtw89_8852bu` | **Dedicated USB** (ch 149/44) | Works as secondary adapter via hidden AP/P2P-GO |
| Qualcomm WCN6855 / WCN7850 | `ath11k_pci` / `ath12k` | **Unsupported** | Firmware/driver blocks required monitor injection; use USB adapter or Local Wi-Fi Fallback |

---

## Using a Secondary USB Wi-Fi Adapter

If your laptop's internal Wi-Fi card is unsupported or you want permanent zero-interruption internet regardless of your router's Wi-Fi channel:

1. Plug in a supported USB Wi-Fi adapter (recommended: **MediaTek MT7612U** / `mt76x2u` or **Realtek RTL8852BU** / `rtw89_8852bu`).
2. Leave your internal adapter (`wlan0`) connected to your normal Wi-Fi network.
3. Disconnect the USB adapter (`wlan1`) in KDE Plasma's network applet so it stays idle.
4. In AirBridge **Settings -> Wi-Fi Adapter**, select `wlan1`.
5. AirBridge will run native AWDL exclusively on `wlan1` while `wlan0` stays connected on any channel!
