# AirBridge Troubleshooting Guide

---

## 1. `Couldn't start AWDL: No such device (os error 19)` (`ENODEV` on `/dev/net/tun`)

**Cause (very common on CachyOS / Arch Linux rolling releases):**
Pacman upgraded your Linux kernel (for example `7.3.8-1-cachyos` -> `7.3.9-1-cachyos`), removing `/lib/modules/<running-kernel>/` from disk before you rebooted. Because `CONFIG_TUN=m` is a loadable kernel module, opening `/dev/net/tun` to create `awdl0` fails with `ENODEV` until you reboot into the newly installed kernel.

**Fix:**
1. Reboot your laptop into the updated kernel.
2. Verify with `airbridge-cli doctor` — **TUN/TAP driver (/dev/net/tun)** should report **OK**.

---

## 2. iPhone Does Not See "Lenovo LOQ" in AirDrop

Check these items in order:
1. **Start AirBridge receiving FIRST**, then open **Share -> AirDrop** on your iPhone (iOS searches immediately when the share sheet opens).
2. On iPhone: set **Settings -> General -> AirDrop** to **Everyone for 10 Minutes** (*Contacts Only* requires Apple-signed identity certificates).
3. **Firewall (UFW / firewalld):** Ensure `awdl0` allows incoming mDNS (UDP 5353) and AirDrop HTTPS (TCP 8770–8771):
   ```bash
   sudo ufw allow in on awdl0 proto udp to any port 5353 comment "AirBridge mDNS on AWDL"
   sudo ufw allow in on awdl0 proto tcp to any port 8770:8771 comment "AirBridge HTTPS on AWDL"
   ```
4. **Wi-Fi Channel:** In **Shared mode**, your router must be on channel **6, 44, or 149**. If your router is on another channel (e.g. 36 or 100), either switch the router to channel 44/149 or approve **Borrow mode** when prompted.
5. **iPhone Personal Hotspot:** If your laptop is tethered to the same iPhone's Personal Hotspot, iOS may sometimes limit simultaneous Hotspot + AWDL discovery. Testing on a regular Wi-Fi AP or using Borrow mode on channel 149 avoids contention.
6. **Stuck iOS AirDrop daemon:** Occasionally iOS's `sharingd` stops discovering non-Apple peers after repeated tests; toggling Wi-Fi off/on or restarting the iPhone clears it.

---

## 3. Sending to iPhone Finds No Devices

- Keep the iPhone **unlocked** with its share sheet **closed** (when the share sheet is open, the iPhone acts as a sender and stops advertising as a receiver).
- Confirm AirDrop is still on **Everyone for 10 Minutes** (iOS automatically reverts to Contacts Only after 10 minutes).
- Confirm Bluetooth is powered on (`airbridge-cli doctor` -> `powered=true`, `ble_adv=true`).

---

## 4. Wi-Fi Did Not Reconnect After an Unexpected Crash

AirBridge's helper records every network change to `/run/airbridge/` before applying it and restores Wi-Fi automatically on exit, `SIGTERM`, or parent crash. If a hard power event or `SIGKILL` interrupted teardown:

- Click **Recover Wi-Fi** in the **Diagnostics** or **Settings** page, **or** run:
  ```bash
  airbridge-cli recover
  ```

---

## 5. KWin Wayland Background Blur

AirBridge requests native transparency and compositor backdrop blur (`transparent: true`, `blur: true`) from KWin automatically, with a graceful frosted translucent fallback if blur is disabled.

To verify KWin blur is enabled on KDE Plasma 6:
- **System Settings -> Window Management -> Desktop Effects -> Blur** (enabled).

---

## 6. Measuring Resource Usage

AirBridge uses Iced with `tiny-skia` and `iced::daemon` mode so closing the window releases surface buffers while keeping the KDE system tray alive:

```bash
ps -o pid,rss,vsz,%cpu,comm -p $(pgrep -x airbridge)
```

---

## 7. Opening Received `.HEIC` / `.HEIF` Photos on KDE Plasma

AirBridge advertises Version 3 `ReceiverMediaCapabilities` so iOS transfers photos in original `.HEIC` quality without lossy JPEG recompression. On Arch Linux / CachyOS with KDE Plasma, install `libheif` so **Gwenview** and **Dolphin** thumbnails open `.heic` files natively:

```bash
sudo pacman -S libheif
```
