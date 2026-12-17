//! Core backend library for AirBridge: native AirDrop (AWDL + BLE + mDNS + TLS),
//! hardware diagnostics, TOML configuration, SQLite transfer history, KDE desktop
//! notifications, and an explicitly opt-in Safari/QR local fallback server.

pub mod ble;
pub mod config;
pub mod diagnostics;
pub mod engine;
pub mod fallback;
pub mod helper_ipc;
pub mod history;
pub mod notify;

pub use config::{AppConfig, RadioModePreference, ThemeMode};
pub use diagnostics::{CompatibilityState, DiagnosticReport, OperatingMode};
pub use engine::{
    AirBridgeCommand, AirBridgeEngine, AirBridgeEvent, AirBridgeStatus, IncomingRequestInfo,
    PeerDevice, TransferDirection, TransferProgressInfo, TransferState,
};
pub use history::{HistoryEntry, HistoryStatus, TransferHistory};
