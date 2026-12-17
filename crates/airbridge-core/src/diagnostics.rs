//! Hardware, wireless driver, Bluetooth LE, firewall, and AWDL compatibility diagnostics.
//!
//! Policy: NEVER report `FullyCompatible` without verified real transfer evidence on the
//! current hardware fingerprint.

use crate::config::AppConfig;
use crate::helper_ipc::find_helper_binary;
use owly_radio::nl80211::IfType;
use owly_radio::probe::social_channel;
use owly_radio::quirks::{Mode, Quirks, Status};
use owly_radio::sys::{Ops, System};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;
use std::process::Command;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompatibilityState {
    /// Verified through a real end-to-end AirDrop transfer on this machine.
    FullyCompatible,
    /// Native AirDrop works with constraints (e.g. Borrow mode pauses Wi-Fi on non-social channels).
    PartiallyCompatible,
    /// Hardware is supported upstream, but setup or live verification is still needed.
    AdditionalConfigurationRequired,
    /// Wi-Fi hardware or driver cannot run AWDL monitor/injection.
    UnsupportedHardware,
    /// Hardware is not yet in the tested driver matrix.
    Untested,
}

impl CompatibilityState {
    pub fn label(self) -> &'static str {
        match self {
            Self::FullyCompatible => "Fully compatible",
            Self::PartiallyCompatible => "Partially compatible",
            Self::AdditionalConfigurationRequired => "Additional configuration required",
            Self::UnsupportedHardware => "Unsupported hardware",
            Self::Untested => "Untested",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperatingMode {
    SharedWifiPreserved,
    BorrowWifiPaused,
    SecondaryUsbAdapter,
    Unavailable,
}

impl OperatingMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::SharedWifiPreserved => "Shared mode (Wi-Fi stays connected)",
            Self::BorrowWifiPaused => "Borrow mode (pauses Wi-Fi during session, restores on exit)",
            Self::SecondaryUsbAdapter => "Dedicated secondary USB Wi-Fi adapter",
            Self::Unavailable => "Unavailable",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WifiAdapterInfo {
    pub interface: String,
    pub phy: String,
    pub driver: String,
    pub device_id: Option<String>,
    pub mac: Option<String>,
    pub is_usb: bool,
    pub supports_monitor: bool,
    pub supports_active_monitor: bool,
    pub supports_adhoc: bool,
    pub supports_p2p_go: bool,
    pub rfkill_blocked: bool,
    pub connected_ssid: Option<String>,
    pub current_freq_mhz: Option<u32>,
    pub current_channel: Option<u8>,
    pub on_social_channel: bool,
    pub tx_social_channels: Vec<u8>,
    pub quirk_status: String,
    pub quirk_mode: String,
    pub notes: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BluetoothAdapterInfo {
    pub adapter_id: String,
    pub address: Option<String>,
    pub powered: bool,
    pub ble_advertising_supported: bool,
    pub max_adv_instances: u8,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DependencyStatus {
    pub name: String,
    pub available: bool,
    pub details: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiagnosticIssue {
    pub severity: String, // "error", "warning", "info"
    pub title: String,
    pub recommendation: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiagnosticReport {
    pub kernel_version: String,
    pub regulatory_domain: Option<String>,
    pub wifi_adapters: Vec<WifiAdapterInfo>,
    pub selected_wifi: Option<String>,
    pub hardware_fingerprint: Option<String>,
    pub bluetooth_adapters: Vec<BluetoothAdapterInfo>,
    pub awdl_available: bool,
    pub operating_mode: OperatingMode,
    pub compatibility: CompatibilityState,
    pub real_transfer_verified: bool,
    pub ufw_enabled: bool,
    pub ufw_awdl_allowed: Option<bool>,
    pub dependencies: Vec<DependencyStatus>,
    pub issues: Vec<DiagnosticIssue>,
}

/// Runs a complete, read-only system diagnostic without requiring root privileges.
pub fn run_diagnostics(config: &AppConfig) -> DiagnosticReport {
    let ops = System;
    let quirks = Quirks::load(Path::new(owly_radio::quirks::OVERRIDES))
        .unwrap_or_else(|_| Quirks::parse("").expect("empty quirks"));

    let kernel_version = fs::read_to_string("/proc/sys/kernel/osrelease")
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|_| "unknown".into());
    let regdom = ops.regdom();

    let wifi_names = ops.wifi_interfaces();
    let mut wifi_adapters = Vec::new();
    for iface in wifi_names {
        if matches!(
            iface.as_str(),
            "awdl0" | "owlymon0" | "owlyibss0" | "owlyap0" | "owlygo0"
        ) {
            continue;
        }
        let driver = ops.driver(&iface).unwrap_or_else(|| "unknown".into());
        let device_id = ops.device_id(&iface);
        let phy = ops.phy(&iface).unwrap_or_else(|| "unknown".into());
        let wiphy = ops.wiphy(&phy);
        let mac = ops.mac(&iface).map(|m| m.to_string());
        let freq = ops.link_freq(&iface);
        let current_channel = freq.and_then(freq_to_channel);
        let on_social = freq.and_then(social_channel).is_some();
        let is_usb = is_usb_net_device(&iface);
        let rfkill_blocked = ops.rfkill_blocked(&phy);

        let supports_monitor = wiphy.as_ref().is_some_and(|w| w.supports(IfType::Monitor));
        let supports_active_monitor = wiphy.as_ref().is_some_and(|w| w.active_monitor);
        let supports_adhoc = wiphy.as_ref().is_some_and(|w| w.supports(IfType::Adhoc));
        let supports_p2p_go = wiphy.as_ref().is_some_and(|w| w.supports(IfType::P2pGo));

        let mut tx_social_channels = Vec::new();
        if let Some(w) = &wiphy {
            for (ch, f) in owly_radio::probe::SOCIAL {
                if w.channel(f).is_some_and(|c| c.may_transmit()) {
                    tx_social_channels.push(ch);
                }
            }
        }

        let (quirk, _src) = quirks.get(&driver, device_id.as_deref());
        let connected_ssid = read_connected_ssid(&iface);

        wifi_adapters.push(WifiAdapterInfo {
            interface: iface,
            phy,
            driver,
            device_id,
            mac,
            is_usb,
            supports_monitor,
            supports_active_monitor,
            supports_adhoc,
            supports_p2p_go,
            rfkill_blocked,
            connected_ssid,
            current_freq_mhz: freq,
            current_channel,
            on_social_channel: on_social,
            tx_social_channels,
            quirk_status: format!("{:?}", quirk.status).to_lowercase(),
            quirk_mode: quirk.mode.to_string(),
            notes: quirk.notes.clone(),
        });
    }

    // Select active adapter (configured, else secondary USB if present, else primary)
    let selected = config
        .wifi_interface
        .as_deref()
        .and_then(|name| wifi_adapters.iter().find(|a| a.interface == name))
        .or_else(|| wifi_adapters.first());

    let selected_wifi = selected.map(|a| a.interface.clone());
    let hardware_fingerprint = selected.map(|a| {
        format!(
            "{}:{}",
            a.driver,
            a.device_id.as_deref().unwrap_or("unknown")
        )
    });

    let bluetooth_adapters = probe_bluetooth_adapters();
    let (ufw_enabled, ufw_awdl_allowed) = probe_ufw_status();

    let helper_bin = find_helper_binary();
    let pkexec_ok = which_exists("pkexec");
    let nm_ok = Path::new("/run/dbus/system_bus_socket").exists() && which_exists("nmcli");
    let bluez_ok = !bluetooth_adapters.is_empty();
    let hostapd_ok = which_exists("hostapd");
    let (tun_ok, tun_details, kernel_reboot_needed) = probe_tun_support(&kernel_version);

    let dependencies = vec![
        DependencyStatus {
            name: "TUN/TAP driver (/dev/net/tun)".into(),
            available: tun_ok,
            details: tun_details,
        },
        DependencyStatus {
            name: "airbridge-helper".into(),
            available: helper_bin.is_some(),
            details: helper_bin
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "Not built/installed yet".into()),
        },
        DependencyStatus {
            name: "Polkit (pkexec)".into(),
            available: pkexec_ok,
            details: if pkexec_ok {
                "Available for minimal privileged radio operations".into()
            } else {
                "pkexec missing; install polkit".into()
            },
        },
        DependencyStatus {
            name: "NetworkManager".into(),
            available: nm_ok,
            details: if nm_ok {
                "Running (D-Bus / nmcli available)".into()
            } else {
                "NetworkManager or system D-Bus unavailable".into()
            },
        },
        DependencyStatus {
            name: "BlueZ (Bluetooth LE)".into(),
            available: bluez_ok,
            details: if bluez_ok {
                format!("{} adapter(s) detected", bluetooth_adapters.len())
            } else {
                "No Bluetooth adapter detected via sysfs/BlueZ".into()
            },
        },
        DependencyStatus {
            name: "hostapd (optional)".into(),
            available: hostapd_ok,
            details: if hostapd_ok {
                "Available for hidden AP fallback".into()
            } else {
                "Not installed (not required: AirBridge uses Shared mode or native nl80211 P2P-GO)"
                    .into()
            },
        },
    ];

    let mut issues = Vec::new();
    let mut awdl_available = false;
    let mut operating_mode = OperatingMode::Unavailable;
    let mut compatibility = CompatibilityState::UnsupportedHardware;

    let real_transfer_verified = hardware_fingerprint.is_some()
        && config.verified_hardware_fingerprint == hardware_fingerprint;

    if let Some(wifi) = selected {
        let (quirk, _) = quirks.get(&wifi.driver, wifi.device_id.as_deref());
        let has_secondary_usb = wifi_adapters.len() > 1 && wifi.is_usb;

        if wifi.rfkill_blocked {
            issues.push(DiagnosticIssue {
                severity: "error".into(),
                title: format!("Wi-Fi radio ({}) is blocked by rfkill", wifi.interface),
                recommendation:
                    "Enable Wi-Fi in KDE Plasma network settings or run `rfkill unblock wifi`."
                        .into(),
            });
        }
        if !wifi.supports_monitor {
            issues.push(DiagnosticIssue {
                severity: "error".into(),
                title: format!("{} ({}) does not advertise monitor mode", wifi.interface, wifi.driver),
                recommendation: "Native AWDL requires monitor mode + frame injection. Consider a compatible USB Wi-Fi adapter (e.g. MediaTek MT7612U or Realtek RTL8852BU) or use the optional Local Wi-Fi Fallback (Safari/QR).".into(),
            });
        } else if wifi.tx_social_channels.is_empty() {
            issues.push(DiagnosticIssue {
                severity: "error".into(),
                title: "No AirDrop channels (6, 44, 149) permit transmission in current regulatory domain".into(),
                recommendation: format!(
                    "Current regulatory domain is {:?}. Channels 6, 44, or 149 must allow TX (non-No-IR) for native AWDL.",
                    regdom
                ),
            });
        } else {
            awdl_available = quirk.status != Status::Broken || config.allow_untested_hardware;

            if has_secondary_usb {
                operating_mode = OperatingMode::SecondaryUsbAdapter;
            } else if quirk.mode == Mode::Shared && wifi.on_social_channel {
                operating_mode = OperatingMode::SharedWifiPreserved;
            } else if wifi.supports_p2p_go || wifi.supports_adhoc || hostapd_ok {
                operating_mode = OperatingMode::BorrowWifiPaused;
            }

            if quirk.status == Status::Broken {
                compatibility = CompatibilityState::UnsupportedHardware;
                for issue_text in &quirk.issues {
                    issues.push(DiagnosticIssue {
                        severity: "error".into(),
                        title: format!("Known hardware issue on {}", wifi.driver),
                        recommendation: issue_text.clone(),
                    });
                }
            } else if quirk.status == Status::Untested {
                compatibility = CompatibilityState::Untested;
                issues.push(DiagnosticIssue {
                    severity: "warning".into(),
                    title: format!("Wi-Fi driver `{}` is not yet verified in the quirks matrix", wifi.driver),
                    recommendation: "Enable 'Allow untested hardware' in Settings to test native AWDL, or use a tested USB adapter.".into(),
                });
            } else {
                // Upstream tested card! Check if anything still needs configuration or real verification.
                if operating_mode == OperatingMode::BorrowWifiPaused
                    && !config.allow_borrow_wifi_disconnect
                {
                    issues.push(DiagnosticIssue {
                        severity: "warning".into(),
                        title: match wifi.current_channel {
                            Some(ch) => format!(
                                "Current Wi-Fi is on channel {ch} (AWDL Shared mode requires channel 6, 44, or 149)"
                            ),
                            None => "Wi-Fi is not currently connected on an AWDL social channel (6, 44, or 149)".into(),
                        },
                        recommendation: "Connect to a router on channel 6, 44, or 149 for zero-interruption Shared mode, or grant permission in Settings for temporary Borrow mode (pauses Wi-Fi during transfers and automatically restores it).".into(),
                    });
                }

                if ufw_enabled && ufw_awdl_allowed != Some(true) {
                    issues.push(DiagnosticIssue {
                        severity: "warning".into(),
                        title: "UFW firewall is enabled and may block incoming AirDrop connections on awdl0".into(),
                        recommendation: "Allow AirDrop strictly on the awdl0 interface: `sudo ufw allow in on awdl0 proto udp to any port 5353 && sudo ufw allow in on awdl0 proto tcp to any port 8770:8771`.".into(),
                    });
                }

                if !tun_ok {
                    issues.push(DiagnosticIssue {
                        severity: "error".into(),
                        title: if kernel_reboot_needed {
                            format!("Kernel updated without reboot ({kernel_version} modules missing; /dev/net/tun unavailable)")
                        } else {
                            "Linux TUN/TAP driver (/dev/net/tun) is unavailable".into()
                        },
                        recommendation: if kernel_reboot_needed {
                            "Reboot into your newly installed kernel so the kernel can load the `tun` module needed to create `awdl0`.".into()
                        } else {
                            "Load the kernel `tun` module (`sudo modprobe tun`) so AirBridge can create the virtual `awdl0` network interface.".into()
                        },
                    });
                }

                let missing_setup = !tun_ok
                    || helper_bin.is_none()
                    || !pkexec_ok
                    || (ufw_enabled && ufw_awdl_allowed != Some(true));

                if missing_setup {
                    compatibility = CompatibilityState::AdditionalConfigurationRequired;
                } else if real_transfer_verified {
                    if operating_mode == OperatingMode::SharedWifiPreserved
                        || operating_mode == OperatingMode::SecondaryUsbAdapter
                    {
                        compatibility = CompatibilityState::FullyCompatible;
                    } else {
                        compatibility = CompatibilityState::PartiallyCompatible;
                    }
                } else {
                    // Never claim Full Compatibility until verified by a real transfer!
                    compatibility = CompatibilityState::AdditionalConfigurationRequired;
                    issues.push(DiagnosticIssue {
                        severity: "info".into(),
                        title: "Hardware is upstream-verified, awaiting real iPhone transfer verification".into(),
                        recommendation: "Complete a real transfer with your iPhone to mark this machine as Fully Compatible.".into(),
                    });
                }
            }
        }
    } else {
        issues.push(DiagnosticIssue {
            severity: "error".into(),
            title: "No Wi-Fi adapter detected".into(),
            recommendation: "Connect a compatible Wi-Fi adapter or use Local Wi-Fi Fallback (Safari/QR).".into(),
        });
    }

    if bluetooth_adapters.is_empty() {
        issues.push(DiagnosticIssue {
            severity: "warning".into(),
            title: "No Bluetooth LE adapter detected".into(),
            recommendation:
                "Sending files to an idle iPhone requires Bluetooth LE to wake its AWDL radio."
                    .into(),
        });
    } else if !bluetooth_adapters.iter().any(|b| b.powered) {
        issues.push(DiagnosticIssue {
            severity: "warning".into(),
            title: "Bluetooth adapter is powered off".into(),
            recommendation: "Turn on Bluetooth in KDE Plasma so AirBridge can wake nearby iPhones and listen for AirDrop triggers.".into(),
        });
    }

    DiagnosticReport {
        kernel_version,
        regulatory_domain: regdom,
        wifi_adapters,
        selected_wifi,
        hardware_fingerprint,
        bluetooth_adapters,
        awdl_available,
        operating_mode,
        compatibility,
        real_transfer_verified,
        ufw_enabled,
        ufw_awdl_allowed,
        dependencies,
        issues,
    }
}

fn freq_to_channel(freq: u32) -> Option<u8> {
    if freq == 2484 {
        Some(14)
    } else if (2412..=2472).contains(&freq) {
        Some(((freq - 2407) / 5) as u8)
    } else if (5180..=5885).contains(&freq) {
        Some(((freq - 5000) / 5) as u8)
    } else {
        None
    }
}

fn is_usb_net_device(iface: &str) -> bool {
    let dev = format!("/sys/class/net/{iface}/device");
    fs::canonicalize(&dev)
        .ok()
        .is_some_and(|p| p.to_string_lossy().contains("/usb"))
}

fn read_connected_ssid(iface: &str) -> Option<String> {
    let out = Command::new("iw")
        .args(["dev", iface, "link"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    for line in text.lines() {
        if let Some(rest) = line.trim().strip_prefix("SSID:") {
            let ssid = rest.trim();
            if !ssid.is_empty() {
                return Some(ssid.to_string());
            }
        }
    }
    None
}

fn probe_tun_support(kernel_version: &str) -> (bool, String, bool) {
    let modules_dir = format!("/lib/modules/{kernel_version}");
    let modules_present = Path::new(&modules_dir).is_dir();
    match fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/net/tun")
    {
        Ok(_) => (true, "Ready (/dev/net/tun accessible)".into(), false),
        Err(e) => {
            if !modules_present {
                (
                    false,
                    format!(
                        "Unavailable ({e}); /lib/modules/{kernel_version} missing (pending reboot after kernel update)"
                    ),
                    true,
                )
            } else {
                (false, format!("Unavailable ({e})"), false)
            }
        }
    }
}

fn which_exists(bin: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|paths| std::env::split_paths(&paths).any(|dir| dir.join(bin).is_file()))
}

fn probe_ufw_status() -> (bool, Option<bool>) {
    let enabled = fs::read_to_string("/etc/ufw/ufw.conf")
        .ok()
        .is_some_and(|s| s.lines().any(|l| l.trim() == "ENABLED=yes"));
    if !enabled {
        return (false, Some(true));
    }
    // Check user6.rules / user.rules if readable without root
    let mut awdl_mentioned = None;
    for path in ["/etc/ufw/user6.rules", "/etc/ufw/user.rules"] {
        if let Ok(text) = fs::read_to_string(path) {
            let has_awdl = text.contains("awdl0")
                && (text.contains("8770") || text.contains("8771"))
                && text.contains("5353");
            if has_awdl {
                awdl_mentioned = Some(true);
            } else if awdl_mentioned.is_none() {
                awdl_mentioned = Some(false);
            }
        }
    }
    (true, awdl_mentioned)
}

fn probe_bluetooth_adapters() -> Vec<BluetoothAdapterInfo> {
    let mut adapters = Vec::new();
    let Ok(entries) = fs::read_dir("/sys/class/bluetooth") else {
        return adapters;
    };
    let bt_show = Command::new("bluetoothctl")
        .arg("show")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        .unwrap_or_default();

    let powered_from_ctl = bt_show.contains("Powered: yes");
    let adv_instances: u8 = bt_show
        .lines()
        .find_map(|l| {
            let trimmed = l.trim();
            let rest = trimmed.strip_prefix("SupportedInstances:")?;
            let hex_part = rest.split_whitespace().next()?;
            u8::from_str_radix(hex_part.trim_start_matches("0x"), 16).ok()
        })
        .unwrap_or(0);
    let addr_from_ctl = bt_show.lines().find_map(|l| {
        let rest = l.strip_prefix("Controller ")?;
        rest.split_whitespace().next().map(|s| s.to_string())
    });

    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if !name.starts_with("hci") || name.contains(':') {
            continue;
        }
        adapters.push(BluetoothAdapterInfo {
            adapter_id: name,
            address: addr_from_ctl.clone(),
            powered: powered_from_ctl,
            ble_advertising_supported: adv_instances > 0 || bt_show.contains("Roles: peripheral"),
            max_adv_instances: adv_instances,
        });
    }
    adapters.sort_by(|a, b| a.adapter_id.cmp(&b.adapter_id));
    adapters
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn freq_to_channel_maps_social_channels() {
        assert_eq!(freq_to_channel(2437), Some(6));
        assert_eq!(freq_to_channel(5220), Some(44));
        assert_eq!(freq_to_channel(5745), Some(149));
    }

    #[test]
    fn never_claims_fully_compatible_without_verification() {
        let cfg = AppConfig::default();
        let report = run_diagnostics(&cfg);
        assert_ne!(report.compatibility, CompatibilityState::FullyCompatible);
    }
}
