//! Command-line interface for AirBridge native AirDrop testing, background listening,
//! hardware diagnostics, network recovery, and KDE Dolphin service-menu invocation.

use airbridge_core::config::AppConfig;
use airbridge_core::diagnostics;
use airbridge_core::engine::{
    AirBridgeCommand, AirBridgeEngine, AirBridgeEvent, AirBridgeStatus, TransferState, format_bytes,
};
use clap::{Parser, Subcommand};
use std::io::Write;
use std::path::PathBuf;
use std::time::Duration;

#[derive(Parser, Debug)]
#[command(
    name = "airbridge-cli",
    version,
    about = "AirBridge — Native AirDrop receiver & sender for Linux (CachyOS / KDE Plasma)"
)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand, Debug)]
enum Cmd {
    /// Inspect Wi-Fi chipset, driver, Bluetooth LE, firewall, and AWDL compatibility.
    Doctor {
        #[arg(long)]
        json: bool,
    },
    /// Make this laptop visible in iOS AirDrop and receive incoming files.
    Receive {
        /// Custom device name shown on the iPhone.
        #[arg(long)]
        name: Option<String>,
        /// Destination directory (defaults to ~/Downloads/AirBridge).
        #[arg(long)]
        dir: Option<PathBuf>,
        /// Temporarily pause Wi-Fi (Borrow mode) if current AP is not on channel 6, 44, or 149.
        #[arg(long)]
        borrow: bool,
        /// Auto-disable receiving after this many minutes (default: none).
        #[arg(long)]
        minutes: Option<u32>,
        /// Accept incoming files without interactive prompt (for automated tests only).
        #[arg(long)]
        auto_accept: bool,
        /// Run helper directly without pkexec (only when already root).
        #[arg(long)]
        no_pkexec: bool,
    },
    /// Discover nearby Apple devices accepting AirDrop (wakes idle iPhones via BLE).
    Find {
        /// Discovery duration in seconds.
        #[arg(long, default_value_t = 15)]
        duration: u64,
        #[arg(long)]
        borrow: bool,
        #[arg(long)]
        no_pkexec: bool,
    },
    /// Send one or more files (or a URL) to a nearby Apple device.
    Send {
        /// Recipient device name substring (e.g. "iPhone").
        #[arg(short, long)]
        to: Option<String>,
        /// Send a URL instead of files.
        #[arg(long)]
        url: Option<String>,
        #[arg(long)]
        borrow: bool,
        #[arg(long)]
        no_pkexec: bool,
        /// Files or directories to send.
        paths: Vec<PathBuf>,
    },
    /// Event-driven low-power BLE background listener (Wi-Fi stays untouched).
    Listen,
    /// Restore Wi-Fi and clean up any leftover AWDL interfaces after a crash.
    Recover {
        #[arg(long)]
        no_pkexec: bool,
    },
    /// Start the separate opt-in Local Wi-Fi Fallback (Safari + QR Code).
    Fallback,
}

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let cli = Cli::parse();
    let mut cfg = AppConfig::load();

    match cli.cmd {
        Cmd::Doctor { json } => {
            let report = diagnostics::run_diagnostics(&cfg);
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&report).unwrap_or_default()
                );
                return;
            }
            println!("=== AirBridge Hardware & Network Diagnostics ===");
            println!("Device Name      : {}", cfg.device_name);
            println!("Kernel           : {}", report.kernel_version);
            println!(
                "Regulatory Domain: {}",
                report.regulatory_domain.as_deref().unwrap_or("unknown")
            );
            println!("Compatibility    : {}", report.compatibility.label());
            println!("Operating Mode   : {}", report.operating_mode.label());
            println!(
                "Real Transfer    : {}",
                if report.real_transfer_verified {
                    "VERIFIED on this hardware"
                } else {
                    "Not yet verified with a real iPhone"
                }
            );
            println!(
                "UFW Firewall     : {}",
                if report.ufw_enabled {
                    match report.ufw_awdl_allowed {
                        Some(true) => "Enabled (awdl0 rules detected)",
                        Some(false) => "Enabled (WARNING: awdl0 rules NOT found)",
                        None => "Enabled (check `sudo ufw status` for awdl0 TCP 8771 / UDP 5353)",
                    }
                } else {
                    "Disabled"
                }
            );
            println!("\n--- Wi-Fi Adapters ---");
            for w in &report.wifi_adapters {
                println!(
                    "  {} ({}) driver={} id={} usb={} monitor={} active_mon={} p2p_go={} ch={:?} ssid={:?} social_tx={:?} quirk={}/{}",
                    w.interface,
                    w.phy,
                    w.driver,
                    w.device_id.as_deref().unwrap_or("?"),
                    w.is_usb,
                    w.supports_monitor,
                    w.supports_active_monitor,
                    w.supports_p2p_go,
                    w.current_channel,
                    w.connected_ssid.as_deref().unwrap_or("-"),
                    w.tx_social_channels,
                    w.quirk_status,
                    w.quirk_mode,
                );
            }
            println!("\n--- Bluetooth Adapters ---");
            for b in &report.bluetooth_adapters {
                println!(
                    "  {} addr={} powered={} ble_adv={} max_instances={}",
                    b.adapter_id,
                    b.address.as_deref().unwrap_or("?"),
                    b.powered,
                    b.ble_advertising_supported,
                    b.max_adv_instances,
                );
            }
            println!("\n--- Dependencies ---");
            for d in &report.dependencies {
                println!(
                    "  [{}] {}: {}",
                    if d.available { " OK " } else { "MISS" },
                    d.name,
                    d.details
                );
            }
            if !report.issues.is_empty() {
                println!("\n--- Detected Issues & Recommendations ---");
                for i in &report.issues {
                    println!("  [{}] {}", i.severity.to_uppercase(), i.title);
                    println!("        -> {}", i.recommendation);
                }
            }
        }
        Cmd::Recover { no_pkexec } => {
            match airbridge_core::helper_ipc::run_recover(cfg.wifi_interface.as_deref(), no_pkexec)
                .await
            {
                Ok(msg) => println!("{msg}"),
                Err(e) => {
                    eprintln!("Recover failed: {e}");
                    std::process::exit(1);
                }
            }
        }
        Cmd::Receive {
            name,
            dir,
            borrow,
            minutes,
            auto_accept,
            no_pkexec,
        } => {
            if let Some(n) = name {
                cfg.device_name = n;
            }
            if let Some(d) = dir {
                cfg.download_dir = d;
            }
            if auto_accept {
                cfg.require_confirmation = false;
            }
            let (engine, mut events) = AirBridgeEngine::spawn(cfg.clone());
            engine.send(AirBridgeCommand::StartReceiving {
                timed_minutes: minutes,
                force_borrow: borrow,
                direct_without_pkexec: no_pkexec,
            });

            println!(
                "Starting AirBridge native AirDrop receiver as \"{}\" (saving to {})...",
                cfg.device_name,
                cfg.download_dir.display()
            );
            println!("Press Ctrl-C to stop and restore radio.");

            let ctrl_c = tokio::signal::ctrl_c();
            tokio::pin!(ctrl_c);
            loop {
                tokio::select! {
                    _ = &mut ctrl_c => {
                        println!("\nStopping AirBridge...");
                        engine.send(AirBridgeCommand::StopSession);
                        tokio::time::sleep(Duration::from_millis(800)).await;
                        break;
                    }
                    Some(ev) = events.recv() => {
                        match ev {
                            AirBridgeEvent::Notice(m) => println!("[info] {m}"),
                            AirBridgeEvent::Warning(m) => eprintln!("[warn] {m}"),
                            AirBridgeEvent::Error(m) => {
                                eprintln!("[error] {m}");
                            }
                            AirBridgeEvent::BorrowPermissionRequired { reason, .. } => {
                                eprintln!("[permission required] {reason}");
                                eprintln!("Re-run with `--borrow` to explicitly permit temporarily pausing Wi-Fi.");
                                break;
                            }
                            AirBridgeEvent::IncomingRequest(req) => {
                                println!(
                                    "\n>>> Incoming AirDrop from {} ({}): {} ({}, {} item(s), {})",
                                    req.sender_name,
                                    req.sender_model,
                                    req.summary_name,
                                    req.file_type,
                                    req.file_count,
                                    format_bytes(req.total_bytes),
                                );
                                println!("Click Accept/Decline in the KDE notification, or type y/n + Enter:");
                                let _ = std::io::stdout().flush();
                                let eng_tx = engine.sender();
                                let req_id = req.id;
                                tokio::task::spawn_blocking(move || {
                                    let mut line = String::new();
                                    if std::io::stdin().read_line(&mut line).is_ok() {
                                        let trimmed = line.trim().to_ascii_lowercase();
                                        if matches!(trimmed.as_str(), "y" | "yes") {
                                            let _ = eng_tx.send(AirBridgeCommand::AcceptIncoming(req_id));
                                        } else if matches!(trimmed.as_str(), "n" | "no") {
                                            let _ = eng_tx.send(AirBridgeCommand::DeclineIncoming(req_id));
                                        }
                                    }
                                });
                            }
                            AirBridgeEvent::TransferUpdated(t) => {
                                match &t.state {
                                    TransferState::Active => {
                                        let pct = if t.total_bytes > 0 {
                                            (t.transferred_bytes as f64 / t.total_bytes as f64) * 100.0
                                        } else {
                                            0.0
                                        };
                                        eprint!(
                                            "\r[rx] {} — {:.1}% ({}/{}) @ {}/s   ",
                                            t.summary_name,
                                            pct,
                                            format_bytes(t.transferred_bytes),
                                            format_bytes(t.total_bytes),
                                            format_bytes(t.speed_bps),
                                        );
                                    }
                                    TransferState::Completed => {
                                        eprintln!();
                                        println!(
                                            "[done] Received {} from {} ({}, avg {}/s)",
                                            t.summary_name,
                                            t.peer_name,
                                            format_bytes(t.transferred_bytes),
                                            format_bytes(t.speed_bps),
                                        );
                                        for p in &t.saved_paths {
                                            println!("       -> {}", p.display());
                                        }
                                    }
                                    TransferState::Failed(r) => {
                                        eprintln!("\n[failed] {}: {r}", t.summary_name);
                                    }
                                    TransferState::Declined => {
                                        println!("[declined] {}", t.summary_name);
                                    }
                                    TransferState::Cancelled => {
                                        println!("[cancelled] {}", t.summary_name);
                                    }
                                    TransferState::PendingConfirmation => {}
                                }
                            }
                            AirBridgeEvent::Status(AirBridgeStatus::Error(e)) => {
                                eprintln!("[status error] {e}");
                                break;
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
        Cmd::Find {
            duration,
            borrow,
            no_pkexec,
        } => {
            let (engine, mut events) = AirBridgeEngine::spawn(cfg);
            engine.send(AirBridgeCommand::StartDiscovery {
                force_borrow: borrow,
                direct_without_pkexec: no_pkexec,
            });
            let deadline = tokio::time::sleep(Duration::from_secs(duration));
            tokio::pin!(deadline);
            println!("Searching for nearby Apple AirDrop receivers for {duration}s...");
            loop {
                tokio::select! {
                    () = &mut deadline => break,
                    _ = tokio::signal::ctrl_c() => break,
                    Some(ev) = events.recv() => {
                        match ev {
                            AirBridgeEvent::PeerDiscovered(p) => {
                                println!("  FOUND: {} ({}) [id={}, addr={}]", p.name, p.model, p.id, p.addr);
                            }
                            AirBridgeEvent::PeerLost(id) => {
                                println!("  LOST : {id}");
                            }
                            AirBridgeEvent::Notice(m) => eprintln!("[info] {m}"),
                            AirBridgeEvent::Warning(m) => eprintln!("[warn] {m}"),
                            AirBridgeEvent::Error(m) => eprintln!("[error] {m}"),
                            AirBridgeEvent::BorrowPermissionRequired { reason, .. } => {
                                eprintln!("[permission required] {reason}");
                                break;
                            }
                            _ => {}
                        }
                    }
                }
            }
            engine.send(AirBridgeCommand::StopSession);
            tokio::time::sleep(Duration::from_millis(600)).await;
        }
        Cmd::Send {
            to,
            url,
            borrow,
            no_pkexec,
            paths,
        } => {
            if url.is_none() && paths.is_empty() {
                eprintln!("Provide at least one file path or `--url <URL>`.");
                std::process::exit(1);
            }
            let (engine, mut events) = AirBridgeEngine::spawn(cfg);
            engine.send(AirBridgeCommand::StartDiscovery {
                force_borrow: borrow,
                direct_without_pkexec: no_pkexec,
            });
            println!("Waking nearby Apple devices via BLE & searching on AWDL...");
            let mut sent_started = false;
            let needle = to.map(|s| s.to_ascii_lowercase());
            let timeout = tokio::time::sleep(Duration::from_secs(45));
            tokio::pin!(timeout);

            loop {
                tokio::select! {
                    () = &mut timeout, if !sent_started => {
                        eprintln!("Timed out without finding a matching Apple device. Make sure the iPhone is unlocked with AirDrop set to Everyone for 10 Minutes.");
                        break;
                    }
                    _ = tokio::signal::ctrl_c() => break,
                    Some(ev) = events.recv() => {
                        match ev {
                            AirBridgeEvent::PeerDiscovered(p) if !sent_started => {
                                println!("  Discovered: {} ({})", p.name, p.model);
                                let matched = match &needle {
                                    Some(n) => p.name.to_ascii_lowercase().contains(n),
                                    None => p.model != "Apple Device" || true,
                                };
                                if matched && p.name != p.id {
                                    sent_started = true;
                                    println!("Sending to {}...", p.name);
                                    if let Some(u) = url.clone() {
                                        engine.send(AirBridgeCommand::SendUrls {
                                            peer_id: p.id,
                                            urls: vec![u],
                                        });
                                    } else {
                                        engine.send(AirBridgeCommand::SendFiles {
                                            peer_id: p.id,
                                            paths: paths.clone(),
                                        });
                                    }
                                }
                            }
                            AirBridgeEvent::TransferUpdated(t) => match &t.state {
                                TransferState::Active => {
                                    let pct = if t.total_bytes > 0 {
                                        (t.transferred_bytes as f64 / t.total_bytes as f64) * 100.0
                                    } else {
                                        0.0
                                    };
                                    eprint!(
                                        "\r[tx] {} — {:.1}% ({}/{}) @ {}/s   ",
                                        t.summary_name,
                                        pct,
                                        format_bytes(t.transferred_bytes),
                                        format_bytes(t.total_bytes),
                                        format_bytes(t.speed_bps),
                                    );
                                }
                                TransferState::Completed => {
                                    eprintln!();
                                    println!("[done] Sent {} to {}", t.summary_name, t.peer_name);
                                    break;
                                }
                                TransferState::Declined => {
                                    eprintln!("\n[declined] {} declined the transfer.", t.peer_name);
                                    break;
                                }
                                TransferState::Failed(r) => {
                                    eprintln!("\n[failed] {r}");
                                    break;
                                }
                                TransferState::Cancelled => break,
                                TransferState::PendingConfirmation => {
                                    println!("Waiting for {} to accept on screen...", t.peer_name);
                                }
                            },
                            AirBridgeEvent::Error(m) => {
                                eprintln!("[error] {m}");
                                if !sent_started {
                                    break;
                                }
                            }
                            AirBridgeEvent::BorrowPermissionRequired { reason, .. } => {
                                eprintln!("[permission required] {reason}");
                                break;
                            }
                            _ => {}
                        }
                    }
                }
            }
            engine.send(AirBridgeCommand::StopSession);
            tokio::time::sleep(Duration::from_millis(600)).await;
        }
        Cmd::Listen => {
            let (engine, mut events) = AirBridgeEngine::spawn(cfg);
            engine.send(AirBridgeCommand::StartBleListener);
            println!(
                "Listening for Apple AirDrop BLE advertisements (Wi-Fi untouched). Press Ctrl-C to stop."
            );
            let ctrl_c = tokio::signal::ctrl_c();
            tokio::pin!(ctrl_c);
            loop {
                tokio::select! {
                    _ = &mut ctrl_c => break,
                    Some(ev) = events.recv() => {
                        match ev {
                            AirBridgeEvent::BleWakeDetected => {
                                println!("[ble] Nearby Apple device opened Share -> AirDrop!");
                            }
                            AirBridgeEvent::Notice(m) => println!("[info] {m}"),
                            AirBridgeEvent::Error(m) => {
                                eprintln!("[error] {m}");
                                break;
                            }
                            _ => {}
                        }
                    }
                }
            }
            engine.send(AirBridgeCommand::StopBleListener);
        }
        Cmd::Fallback => {
            let (engine, mut events) = AirBridgeEngine::spawn(cfg);
            engine.send(AirBridgeCommand::StartFallback);
            println!("Starting Local Wi-Fi Fallback (Safari + QR)...");
            let ctrl_c = tokio::signal::ctrl_c();
            tokio::pin!(ctrl_c);
            loop {
                tokio::select! {
                    _ = &mut ctrl_c => break,
                    Some(ev) = events.recv() => {
                        match ev {
                            AirBridgeEvent::FallbackStarted(info) => {
                                println!("Local Wi-Fi Fallback URL: {}", info.url);
                                println!("Open in Safari on your iPhone (same local Wi-Fi). Ctrl-C to stop.");
                            }
                            AirBridgeEvent::TransferUpdated(t) => {
                                println!("[fallback] Received {} ({})", t.summary_name, format_bytes(t.transferred_bytes));
                            }
                            AirBridgeEvent::Error(e) => {
                                eprintln!("[error] {e}");
                                break;
                            }
                            _ => {}
                        }
                    }
                }
            }
            engine.send(AirBridgeCommand::StopFallback);
        }
    }
}
