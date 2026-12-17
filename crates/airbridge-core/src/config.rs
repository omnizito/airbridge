//! TOML configuration for AirBridge (`~/.config/airbridge/config.toml`).

use serde::{Deserialize, Serialize};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemeMode {
    #[default]
    Dark,
    Light,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RadioModePreference {
    /// Prefer Shared mode (keep Wi-Fi connected on ch 6/44/149); only offer
    /// Borrow mode when explicitly authorized by the user.
    #[default]
    Auto,
    /// Require Shared mode (never disconnect Wi-Fi).
    SharedOnly,
    /// Borrow mode (temporarily pause Wi-Fi on non-AWDL channels and restore on exit).
    Borrow,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    /// Name displayed to nearby Apple devices in the iOS AirDrop share sheet.
    pub device_name: String,
    /// Destination directory for received files (default: `~/Downloads/AirBridge`).
    pub download_dir: PathBuf,
    /// Launch AirBridge at KDE Plasma login.
    pub launch_at_startup: bool,
    /// Start hidden in the system tray.
    pub start_minimized: bool,
    /// Keep running in the KDE system tray when closing the main window.
    pub minimize_to_tray: bool,
    /// Show native KDE desktop notifications for incoming & completed transfers.
    pub desktop_notifications: bool,
    /// Play subtle system sound cues on transfer arrival / completion.
    pub sound_effects: bool,
    /// UI theme (`dark` by default).
    pub theme: ThemeMode,
    /// Preferred Bluetooth adapter (e.g. `hci0`), or `None` for automatic.
    pub bluetooth_adapter: Option<String>,
    /// Preferred Wi-Fi interface (e.g. `wlan0`, or a secondary USB adapter `wlan1`).
    pub wifi_interface: Option<String>,
    /// Preferred AWDL radio operating mode.
    pub radio_mode: RadioModePreference,
    /// Explicit user permission to temporarily pause Wi-Fi in Borrow mode when
    /// the current Wi-Fi AP is not on an AWDL social channel (6, 44, or 149).
    pub allow_borrow_wifi_disconnect: bool,
    /// Preferred channel order in Borrow/Exclusive mode (social channels: 44, 149, 6).
    pub borrow_channels: Vec<u8>,
    /// Require explicit user confirmation for every incoming transfer (default: true).
    pub require_confirmation: bool,
    /// Maximum incoming transfer size in GiB (default: 16 GiB; ODC CPIO supports up to 8 GiB/file).
    pub max_transfer_size_gib: u64,
    /// Advertise Version 3 HEIC/HEIF/HEVC media capabilities to preserve original quality.
    pub preserve_original_media: bool,
    /// Allow running on hardware marked untested in the driver quirks table.
    pub allow_untested_hardware: bool,
    /// Enable background event-driven BLE AirDrop wake-up listener when idle.
    pub ble_background_listener: bool,
    /// Driver/device fingerprint for which a real end-to-end transfer has been verified.
    pub verified_hardware_fingerprint: Option<String>,
    /// Timestamp (RFC3339) of the last verified real AirDrop transfer on this machine.
    pub last_verified_transfer_utc: Option<String>,
}

impl Default for AppConfig {
    fn default() -> Self {
        let download_dir = default_download_dir();
        Self {
            device_name: detect_default_device_name(),
            download_dir,
            launch_at_startup: false,
            start_minimized: false,
            minimize_to_tray: true,
            desktop_notifications: true,
            sound_effects: true,
            theme: ThemeMode::Dark,
            bluetooth_adapter: None,
            wifi_interface: None,
            radio_mode: RadioModePreference::Auto,
            allow_borrow_wifi_disconnect: false,
            borrow_channels: vec![44, 149, 6],
            require_confirmation: true,
            max_transfer_size_gib: 16,
            preserve_original_media: true,
            allow_untested_hardware: false,
            ble_background_listener: false,
            verified_hardware_fingerprint: None,
            last_verified_transfer_utc: None,
        }
    }
}

impl AppConfig {
    pub fn config_path() -> PathBuf {
        dirs::config_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("airbridge")
            .join("config.toml")
    }

    pub fn data_dir() -> PathBuf {
        dirs::data_local_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("airbridge")
    }

    pub fn load() -> Self {
        Self::load_from(&Self::config_path())
    }

    pub fn load_from(path: &Path) -> Self {
        match fs::read_to_string(path) {
            Ok(text) => toml::from_str(&text).unwrap_or_else(|e| {
                tracing::warn!("invalid config at {}: {e}; using defaults", path.display());
                Self::default()
            }),
            Err(_) => Self::default(),
        }
    }

    pub fn save(&self) -> io::Result<()> {
        self.save_to(&Self::config_path())
    }

    pub fn save_to(&self, path: &Path) -> io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let body = toml::to_string_pretty(self).map_err(io::Error::other)?;
        let tmp = path.with_extension("toml.tmp");
        fs::write(&tmp, body)?;
        fs::rename(tmp, path)?;
        self.sync_autostart_entry();
        Ok(())
    }

    /// Synchronizes `~/.config/autostart/airbridge.desktop` with `launch_at_startup`.
    pub fn sync_autostart_entry(&self) {
        let Some(cfg_dir) = dirs::config_dir() else {
            return;
        };
        let autostart = cfg_dir.join("autostart").join("airbridge.desktop");
        if self.launch_at_startup {
            if let Some(parent) = autostart.parent() {
                let _ = fs::create_dir_all(parent);
            }
            let exec = if self.start_minimized {
                "airbridge --minimized"
            } else {
                "airbridge"
            };
            let content = format!(
                "[Desktop Entry]\n\
                 Type=Application\n\
                 Name=AirBridge\n\
                 Comment=Native AirDrop-compatible file transfer for Linux\n\
                 Exec={exec}\n\
                 Icon=airbridge\n\
                 Terminal=false\n\
                 Categories=Network;FileTransfer;\n\
                 X-KDE-autostart-after=panel\n"
            );
            let _ = fs::write(&autostart, content);
        } else if autostart.exists() {
            let _ = fs::remove_file(&autostart);
        }
    }
}

pub fn default_download_dir() -> PathBuf {
    dirs::download_dir()
        .or_else(|| dirs::home_dir().map(|h| h.join("Downloads")))
        .unwrap_or_else(|| PathBuf::from("."))
        .join("AirBridge")
}

/// Detects a clean human-friendly device name from DMI hardware info (e.g. "Lenovo LOQ")
/// before falling back to the system hostname.
pub fn detect_default_device_name() -> String {
    let vendor = read_dmi("sys_vendor");
    let family = read_dmi("product_family");
    let product = read_dmi("product_name");

    if let (Some(v), Some(f)) = (&vendor, &family) {
        let v_clean = clean_vendor(v);
        let f_short = f.split_whitespace().next().unwrap_or(f);
        if !v_clean.is_empty() && !f_short.is_empty() {
            if f_short.eq_ignore_ascii_case(&v_clean) {
                return v_clean;
            }
            return format!("{v_clean} {f_short}");
        }
    }
    if let (Some(v), Some(p)) = (&vendor, &product) {
        let v_clean = clean_vendor(v);
        if !v_clean.is_empty() && !p.is_empty() {
            return format!("{v_clean} {p}");
        }
    }
    fs::read_to_string("/etc/hostname")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "AirBridge Linux".into())
}

fn read_dmi(field: &str) -> Option<String> {
    let raw = fs::read_to_string(format!("/sys/class/dmi/id/{field}")).ok()?;
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("To be filled by O.E.M.")
        || trimmed.eq_ignore_ascii_case("Default string")
    {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn clean_vendor(raw: &str) -> String {
    let lower = raw.to_ascii_lowercase();
    if lower.contains("lenovo") {
        "Lenovo".into()
    } else if lower.contains("dell") {
        "Dell".into()
    } else if lower.contains("asus") {
        "ASUS".into()
    } else if lower.contains("framework") {
        "Framework".into()
    } else if lower.contains("hp") || lower.contains("hewlett") {
        "HP".into()
    } else if lower.contains("acer") {
        "Acer".into()
    } else if lower.contains("msi") {
        "MSI".into()
    } else if lower.contains("thinkpad") {
        "ThinkPad".into()
    } else {
        raw.split_whitespace().next().unwrap_or(raw).to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_toml_config() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let cfg = AppConfig {
            device_name: "Lenovo LOQ".into(),
            theme: ThemeMode::Dark,
            max_transfer_size_gib: 12,
            ..AppConfig::default()
        };
        cfg.save_to(&path).unwrap();
        let loaded = AppConfig::load_from(&path);
        assert_eq!(loaded.device_name, "Lenovo LOQ");
        assert_eq!(loaded.theme, ThemeMode::Dark);
        assert_eq!(loaded.max_transfer_size_gib, 12);
    }

    #[test]
    fn cleans_vendor_names() {
        assert_eq!(clean_vendor("LENOVO"), "Lenovo");
        assert_eq!(clean_vendor("ASUSTeK COMPUTER INC."), "ASUS");
    }
}
