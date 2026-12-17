//! AirBridge native desktop application entry point (`iced::daemon`).
//!
//! Supports:
//! - `--minimized`: start directly in the KDE Plasma system tray with zero window overhead
//! - `--settings`: open directly to the Settings page
//! - `--send <files...>`: invoked by KDE Dolphin ("Send with AirBridge") or CLI; forwards
//!   to an already-running AirBridge instance via `$XDG_RUNTIME_DIR/airbridge.sock` or
//!   starts AirBridge with those files staged for immediate sending.

mod app;
mod icons;
mod ipc;
mod theme;
mod tray;
mod widgets;

use app::{AirBridgeApp, LaunchOptions};
use clap::Parser;
use ipc::IpcRequest;
use std::path::PathBuf;

#[derive(Parser, Debug)]
#[command(
    name = "airbridge",
    version,
    about = "AirBridge — Native AirDrop receiver and sender for Linux (KDE Plasma)"
)]
struct Cli {
    /// Start hidden in the KDE Plasma system tray without opening a window.
    #[arg(long)]
    minimized: bool,
    /// Open directly to the Settings view.
    #[arg(long)]
    settings: bool,
    /// Stage files for immediate sending (used by KDE Dolphin "Send with AirBridge").
    #[arg(long, num_args = 1..)]
    send: Vec<PathBuf>,
}

fn main() -> iced::Result {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let cli = Cli::parse();

    // Check if an existing AirBridge daemon/tray instance is already running.
    if !cli.minimized {
        let ipc_req = if !cli.send.is_empty() {
            IpcRequest::SendFiles {
                paths: cli.send.clone(),
            }
        } else if cli.settings {
            IpcRequest::OpenSettings
        } else {
            IpcRequest::Focus
        };

        let handoff_ok = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .ok()
            .is_some_and(|rt| rt.block_on(ipc::try_send_to_existing(&ipc_req)));

        if handoff_ok {
            tracing::info!("Forwarded request to running AirBridge instance");
            return Ok(());
        }
    }

    let launch = LaunchOptions {
        start_minimized: cli.minimized,
        open_settings: cli.settings,
        initial_send_paths: cli.send,
    };

    iced::daemon(
        move || AirBridgeApp::boot(launch.clone()),
        AirBridgeApp::update,
        AirBridgeApp::view,
    )
    .title(AirBridgeApp::title)
    .theme(AirBridgeApp::theme)
    .style(AirBridgeApp::style)
    .subscription(AirBridgeApp::subscription)
    .antialiasing(true)
    .run()
}
