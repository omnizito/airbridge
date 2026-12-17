//! Typed JSON-lines protocol between the unprivileged AirBridge app/CLI and the
//! minimal Polkit-authorized `airbridge-helper` binary.
//!
//! Security & lifecycle contract (inspired by Samara's helper design):
//! - `airbridge-helper` runs ONLY radio & AWDL setup (`awdl0`).
//! - The GUI, mDNS, TLS, and file extraction NEVER run as root.
//! - The helper exits and restores Wi-Fi automatically as soon as stdin closes
//!   (EOF on parent exit or crash) or SIGTERM is received.

use serde::{Deserialize, Serialize};
use std::io;
use std::net::Ipv6Addr;
use std::path::PathBuf;
use std::process::Stdio;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::mpsc;

/// Radio mode requested from `airbridge-helper`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HelperRadioMode {
    /// Use driver's default mode (`shared` on RTL8852BE when on ch 6/44/149).
    Auto,
    /// Shared mode: Wi-Fi stays connected on ch 6, 44, or 149.
    Shared,
    /// Borrow / Exclusive mode: temporarily pause Wi-Fi and restore on teardown.
    Borrow,
}

impl HelperRadioMode {
    pub fn as_arg(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Shared => "shared",
            Self::Borrow => "borrow",
        }
    }
}

/// Information about a synchronized AWDL peer reported by the helper.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelperPeer {
    pub mac: String,
    pub ipv6: Ipv6Addr,
    pub name: String,
    pub rssi: i8,
}

/// JSON-line events emitted on stdout by `airbridge-helper`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum HelperEvent {
    Notice {
        message: String,
    },
    Warning {
        message: String,
    },
    Up {
        iface: String,
        ifindex: u32,
        mac: String,
        ipv6: Ipv6Addr,
        mode: String,
        wifi_paused: bool,
        announce_count: u32,
        announce_interval_ms: u64,
        announce_pause_ms: u64,
    },
    Peers {
        peers: Vec<HelperPeer>,
    },
    LinkLost {
        reason: String,
    },
    Error {
        message: String,
    },
    Down {
        wifi_restored: bool,
    },
    Recovered {
        ok: bool,
        message: String,
    },
}

/// JSON-line commands written to stdin of `airbridge-helper`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum HelperCommand {
    Stop,
}

/// Locate the `airbridge-helper` executable cleanly for both installed and dev builds.
pub fn find_helper_binary() -> Option<PathBuf> {
    if let Ok(explicit) = std::env::var("AIRBRIDGE_HELPER") {
        let p = PathBuf::from(explicit);
        if p.is_file() {
            return Some(p);
        }
    }
    // Installed privileged path (matched by Polkit policy)
    for installed in [
        "/usr/lib/airbridge/airbridge-helper",
        "/usr/local/lib/airbridge/airbridge-helper",
    ] {
        let p = PathBuf::from(installed);
        if p.is_file() {
            return Some(p);
        }
    }
    // Sibling binary in cargo target/debug or target/release
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let sibling = dir.join("airbridge-helper");
        if sibling.is_file() {
            return Some(sibling);
        }
    }
    None
}

#[derive(Debug, Clone)]
pub struct HelperLaunchOptions {
    pub wifi_interface: Option<String>,
    pub mode: HelperRadioMode,
    pub hostname: String,
    pub channels: Vec<u8>,
    pub allow_untested: bool,
    /// When true, invoke `airbridge-helper` directly (only works if already root).
    pub direct_without_pkexec: bool,
}

/// Handle to a live `airbridge-helper` child process.
/// Dropping this handle closes the helper's stdin, immediately triggering fail-safe teardown.
pub struct HelperProcess {
    child: Child,
    stdin: Option<ChildStdin>,
}

impl HelperProcess {
    /// Spawns `airbridge-helper up ...` (via `pkexec` unless running as root or opted out).
    pub async fn spawn_up(
        opts: &HelperLaunchOptions,
    ) -> io::Result<(Self, mpsc::Receiver<HelperEvent>)> {
        let helper_path = find_helper_binary().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "airbridge-helper binary not found (build workspace or install AirBridge)",
            )
        })?;

        let use_pkexec = !opts.direct_without_pkexec && !nix::unistd::geteuid().is_root();
        let mut cmd = if use_pkexec {
            let mut c = Command::new("pkexec");
            c.arg(&helper_path);
            c
        } else {
            Command::new(&helper_path)
        };

        cmd.arg("up")
            .arg("--mode")
            .arg(opts.mode.as_arg())
            .arg("--hostname")
            .arg(&opts.hostname);

        if let Some(iface) = &opts.wifi_interface {
            cmd.arg("--iface").arg(iface);
        }
        if !opts.channels.is_empty() {
            let ch_csv = opts
                .channels
                .iter()
                .map(|c| c.to_string())
                .collect::<Vec<_>>()
                .join(",");
            cmd.arg("--channels").arg(ch_csv);
        }
        if opts.allow_untested {
            cmd.arg("--allow-untested");
        }

        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(false); // Never SIGKILL mid-restore: let stdin EOF trigger clean teardown!

        let mut child = cmd.spawn().map_err(|e| {
            io::Error::new(
                e.kind(),
                format!(
                    "failed to launch {}: {e}",
                    if use_pkexec {
                        "pkexec airbridge-helper"
                    } else {
                        "airbridge-helper"
                    }
                ),
            )
        })?;

        let stdin = child.stdin.take();
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| io::Error::other("helper stdout unavailable"))?;
        let stderr = child.stderr.take();

        let (tx, rx) = mpsc::channel(64);

        if let Some(stderr) = stderr {
            tokio::spawn(async move {
                let mut lines = BufReader::new(stderr).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    tracing::debug!(target: "airbridge_helper", "{line}");
                }
            });
        }

        tokio::spawn(async move {
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                match serde_json::from_str::<HelperEvent>(trimmed) {
                    Ok(ev) => {
                        if tx.send(ev).await.is_err() {
                            break;
                        }
                    }
                    Err(e) => {
                        tracing::debug!("non-JSON helper stdout ({e}): {trimmed}");
                    }
                }
            }
        });

        Ok((Self { child, stdin }, rx))
    }

    /// Gracefully asks the helper to stop and restore the radio, then waits for exit.
    pub async fn stop(&mut self) -> io::Result<()> {
        if let Some(mut stdin) = self.stdin.take() {
            if let Ok(line) = serde_json::to_string(&HelperCommand::Stop) {
                let _ = stdin.write_all(format!("{line}\n").as_bytes()).await;
                let _ = stdin.flush().await;
            }
            drop(stdin); // EOF also signals clean teardown
        }
        let _ = tokio::time::timeout(std::time::Duration::from_secs(12), self.child.wait()).await;
        Ok(())
    }
}

/// Runs `airbridge-helper recover` via Polkit to restore Wi-Fi after any crash.
pub async fn run_recover(
    wifi_interface: Option<&str>,
    direct_without_pkexec: bool,
) -> io::Result<String> {
    let helper_path = find_helper_binary().ok_or_else(|| {
        io::Error::new(io::ErrorKind::NotFound, "airbridge-helper binary not found")
    })?;
    let use_pkexec = !direct_without_pkexec && !nix::unistd::geteuid().is_root();
    let mut cmd = if use_pkexec {
        let mut c = Command::new("pkexec");
        c.arg(&helper_path);
        c
    } else {
        Command::new(&helper_path)
    };
    cmd.arg("recover");
    if let Some(iface) = wifi_interface {
        cmd.arg("--iface").arg(iface);
    }
    let out = cmd.output().await?;
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if out.status.success() {
        for line in stdout.lines() {
            if let Ok(HelperEvent::Recovered { message, .. }) =
                serde_json::from_str::<HelperEvent>(line)
            {
                return Ok(message);
            }
        }
        Ok(if stdout.is_empty() {
            "Network recovery completed.".into()
        } else {
            stdout
        })
    } else {
        Err(io::Error::other(if stderr.is_empty() {
            format!("helper exited with {}", out.status)
        } else {
            stderr
        }))
    }
}
