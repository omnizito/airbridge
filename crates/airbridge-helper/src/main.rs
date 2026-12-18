//! Minimal Polkit-authorized privileged helper for AirBridge.
//!
//! Responsibilities (strictly minimal):
//! - Bring up the AWDL radio interface (`awdl0`) via `owly-radio` (`Shared` mode keeping
//!   Wi-Fi connected on ch 6/44/149, or `Borrow`/`Exclusive` mode with explicit permission).
//! - Record every network mutation to a recovery journal in `/run/airbridge` before making it.
//! - Tear down and restore Wi-Fi automatically on stdin EOF (client exit or crash),
//!   `{"cmd":"stop"}`, SIGTERM, or `airbridge-helper recover`.
//!
//! NEVER runs GUI, mDNS, TLS, or file extraction.

use airbridge_core::helper_ipc::{HelperCommand, HelperEvent, HelperPeer};
use clap::{Parser, Subcommand};
use owly_radio::injection::{Injection, Settings, hostapd};
use owly_radio::quirks::{Mode, Quirks};
use owly_radio::radio::{Backend, LinkState};
use owly_radio::rundir::RunDir;
use owly_radio::sys::System;
use std::io::{BufRead, Write};
use std::path::Path;
use std::sync::Arc;
use tokio::signal::unix::{SignalKind, signal};
use tokio::sync::oneshot;

const RUN_DIR: &str = "/run/airbridge";

#[derive(Parser, Debug)]
#[command(
    name = "airbridge-helper",
    about = "Minimal privileged AWDL radio helper for AirBridge"
)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand, Debug)]
enum Cmd {
    /// Start AWDL (`awdl0`) and keep running until stdin closes or SIGTERM arrives.
    Up {
        /// Wi-Fi interface (e.g. wlan0, wlan1). Auto-detected if omitted.
        #[arg(long)]
        iface: Option<String>,
        /// Radio mode: auto, shared, or borrow.
        #[arg(long, default_value = "auto")]
        mode: String,
        /// AWDL hostname advertised in action frames.
        #[arg(long, default_value = "AirBridge")]
        hostname: String,
        /// Comma-separated preferred social channels for borrow mode (e.g. 44,149,6).
        #[arg(long)]
        channels: Option<String>,
        /// Allow running on hardware marked untested in the quirks table.
        #[arg(long)]
        allow_untested: bool,
    },
    /// Undo any state left behind by a crashed helper session and restore Wi-Fi.
    Recover {
        #[arg(long)]
        iface: Option<String>,
    },
    /// Read-only hardware radio capability probe (no root required).
    Probe {
        #[arg(long)]
        iface: Option<String>,
    },
}

struct TeeStderrFile {
    file: Arc<std::sync::Mutex<std::fs::File>>,
}

impl TeeStderrFile {
    fn new(file: Arc<std::sync::Mutex<std::fs::File>>) -> Self {
        Self { file }
    }
}

impl Write for TeeStderrFile {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let _ = std::io::stderr().write_all(buf);
        if let Ok(mut f) = self.file.lock() {
            let _ = f.write_all(buf);
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        let _ = std::io::stderr().flush();
        if let Ok(mut f) = self.file.lock() {
            let _ = f.flush();
        }
        Ok(())
    }
}

fn emit(ev: &HelperEvent) {
    if let Ok(line) = serde_json::to_string(ev) {
        let mut out = std::io::stdout().lock();
        let _ = writeln!(out, "{line}");
        let _ = out.flush();
    }
}

fn build_settings(
    iface: Option<String>,
    mode: &str,
    hostname: Option<String>,
    channels: Option<String>,
    allow_untested: bool,
) -> Result<Settings, String> {
    let quirks = Quirks::load(Path::new(owly_radio::quirks::OVERRIDES))
        .unwrap_or_else(|_| Quirks::parse("").expect("empty quirks"));

    let force_mode = match mode {
        "shared" => Some(Mode::Shared),
        "borrow" | "exclusive" => Some(Mode::Exclusive),
        _ => None,
    };

    let parsed_channels = channels.map(|csv| {
        csv.split(',')
            .filter_map(|s| s.trim().parse::<u8>().ok())
            .filter(|c| [6, 44, 149].contains(c))
            .collect::<Vec<_>>()
    });

    Ok(Settings {
        station: iface,
        allow_untested,
        reconnect_after: None,
        country: None,
        channels: parsed_channels.filter(|v| !v.is_empty()),
        aggregation: None,
        tx_rate: None,
        tx_amsdu: false,
        hostapd: hostapd(),
        quirks,
        run_dir: RunDir::new(RUN_DIR),
        force_mode,
        hostname,
    })
}

/// Spawns a dedicated thread watching stdin for `{"cmd":"stop"}` or EOF.
fn spawn_stdin_watcher() -> oneshot::Receiver<()> {
    let (tx, rx) = oneshot::channel();
    std::thread::spawn(move || {
        let stdin = std::io::stdin();
        let mut lock = stdin.lock();
        let mut line = String::new();
        loop {
            line.clear();
            match lock.read_line(&mut line) {
                Ok(0) | Err(_) => break, // EOF or closed pipe -> parent exited/crashed
                Ok(_) => {
                    if let Ok(HelperCommand::Stop) = serde_json::from_str(line.trim()) {
                        break;
                    }
                }
            }
        }
        let _ = tx.send(());
    });
    rx
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    // Also mirror helper logs to /run/airbridge/helper.log (0644) when running as root
    // so GUI & CLI diagnostics can inspect live AWDL stats and driver behavior.
    let log_file = if nix::unistd::geteuid().is_root() {
        let _ = std::fs::create_dir_all(RUN_DIR);
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .mode(0o644)
            .open(format!("{RUN_DIR}/helper.log"))
            .ok()
    } else {
        None
    };

    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));

    if let Some(file) = log_file {
        let file = Arc::new(std::sync::Mutex::new(file));
        tracing_subscriber::fmt()
            .with_ansi(false)
            .with_writer(move || TeeStderrFile::new(file.clone()))
            .with_env_filter(filter)
            .init();
    } else {
        tracing_subscriber::fmt()
            .with_writer(std::io::stderr)
            .with_env_filter(filter)
            .init();
    }

    let cli = Cli::parse();

    match cli.cmd {
        Cmd::Probe { iface } => {
            let settings = match build_settings(iface, "auto", None, None, true) {
                Ok(s) => s,
                Err(e) => {
                    emit(&HelperEvent::Error { message: e });
                    std::process::exit(1);
                }
            };
            let backend = Injection::new(Arc::new(System), settings);
            let caps = backend.probe();
            if let Ok(json) = serde_json::to_string_pretty(&caps) {
                println!("{json}");
            }
        }
        Cmd::Recover { iface } => {
            if !nix::unistd::geteuid().is_root() {
                emit(&HelperEvent::Error {
                    message: "airbridge-helper recover must run as root (via pkexec)".into(),
                });
                std::process::exit(1);
            }
            let settings = match build_settings(iface, "auto", None, None, true) {
                Ok(s) => s,
                Err(e) => {
                    emit(&HelperEvent::Error { message: e });
                    std::process::exit(1);
                }
            };
            let mut backend = Injection::new(Arc::new(System), settings);
            match backend.recover().await {
                Ok(()) => emit(&HelperEvent::Recovered {
                    ok: true,
                    message: "AWDL interfaces removed and Wi-Fi connection restored.".into(),
                }),
                Err(e) => {
                    emit(&HelperEvent::Recovered {
                        ok: false,
                        message: format!("Recovery reported an issue: {e}"),
                    });
                    std::process::exit(1);
                }
            }
        }
        Cmd::Up {
            iface,
            mode,
            hostname,
            channels,
            allow_untested,
        } => {
            if !nix::unistd::geteuid().is_root() {
                emit(&HelperEvent::Error {
                    message: "airbridge-helper up must run as root (via pkexec)".into(),
                });
                std::process::exit(1);
            }

            let settings =
                match build_settings(iface, &mode, Some(hostname), channels, allow_untested) {
                    Ok(s) => s,
                    Err(e) => {
                        emit(&HelperEvent::Error { message: e });
                        std::process::exit(1);
                    }
                };

            let requested_borrow = matches!(settings.force_mode, Some(Mode::Exclusive));
            let mut backend = Injection::new(Arc::new(System), settings);

            // Recover any leftover journal from an earlier crash first.
            let _ = backend.recover().await;

            if requested_borrow {
                emit(&HelperEvent::Notice {
                    message: "Starting Borrow mode (Wi-Fi will pause for this session and restore automatically on exit).".into(),
                });
            }

            let link = match backend.up().await {
                Ok(link) => link,
                Err(e) => {
                    emit(&HelperEvent::Error {
                        message: e.to_string(),
                    });
                    let _ = backend.down().await;
                    std::process::exit(1);
                }
            };

            let announce = link.announce.unwrap_or(owly_radio::radio::Announce::SHARED);
            let mode_label = if requested_borrow {
                "Borrow (Wi-Fi paused)"
            } else {
                "Shared (Wi-Fi connected)"
            };

            // Silence systemd-resolved mDNS/LLMNR on awdl0 so AirBridge owns DNS-SD on this link.
            // Per-link setting disappears automatically when awdl0 is torn down.
            for proto in ["mdns", "llmnr"] {
                let _ = std::process::Command::new("resolvectl")
                    .args([proto, &link.name, "no"])
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .status();
            }

            // Verify on-air monitor injection actually leaves the driver before advertising.
            let probe_mac = link.mac;
            let inject_ok = tokio::task::spawn_blocking(move || {
                owly_radio::native::probe_injection(owly_radio::injection::MONITOR, probe_mac)
            })
            .await
            .ok()
            .flatten();
            if inject_ok == Some(false) {
                emit(&HelperEvent::Warning {
                    message: format!(
                        "Monitor frame injection probe failed in {mode_label}: frames injected on {} did not leave the Wi-Fi driver. If your iPhone does not see this laptop, try Borrow mode (temporarily pauses Wi-Fi) or connect to a regular Wi-Fi router on channel 44/149.",
                        owly_radio::injection::MONITOR
                    ),
                });
            }

            emit(&HelperEvent::Up {
                iface: link.name.clone(),
                ifindex: link.index,
                mac: link.mac.to_string(),
                ipv6: link.addr,
                mode: mode_label.into(),
                wifi_paused: requested_borrow,
                announce_count: announce.count,
                announce_interval_ms: announce.interval.as_millis() as u64,
                announce_pause_ms: announce.pause.as_millis() as u64,
            });

            let mut stdin_closed = spawn_stdin_watcher();
            let mut sigterm = signal(SignalKind::terminate()).expect("SIGTERM handler");
            let mut sigint = signal(SignalKind::interrupt()).expect("SIGINT handler");
            let mut state_rx = link.state;
            let mut peers_rx = link.peers;

            loop {
                tokio::select! {
                    _ = &mut stdin_closed => {
                        tracing::info!("parent closed stdin; tearing down AWDL radio cleanly");
                        break;
                    }
                    _ = sigterm.recv() => {
                        tracing::info!("SIGTERM received; tearing down AWDL radio cleanly");
                        break;
                    }
                    _ = sigint.recv() => {
                        tracing::info!("SIGINT received; tearing down AWDL radio cleanly");
                        break;
                    }
                    Ok(()) = state_rx.changed() => {
                        if let LinkState::Lost(reason) = state_rx.borrow().clone() {
                            emit(&HelperEvent::LinkLost { reason });
                            break;
                        }
                    }
                    Ok(()) = peers_rx.changed() => {
                        let peers = peers_rx
                            .borrow()
                            .iter()
                            .map(|p| HelperPeer {
                                mac: p.mac.to_string(),
                                ipv6: p.mac.link_local(),
                                name: p.name.clone(),
                                rssi: p.rssi.unwrap_or(0),
                            })
                            .collect();
                        emit(&HelperEvent::Peers { peers });
                    }
                }
            }

            if let Err(e) = backend.down().await {
                emit(&HelperEvent::Warning {
                    message: format!("Teardown reported warning: {e}"),
                });
            }
            emit(&HelperEvent::Down {
                wifi_restored: requested_borrow,
            });
        }
    }
}
