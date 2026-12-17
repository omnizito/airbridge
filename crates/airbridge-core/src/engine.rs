//! Unified asynchronous AirBridge engine orchestrating:
//! - Minimal privileged AWDL helper (`airbridge-helper` over Polkit)
//! - mDNS `_airdrop._tcp` responder & browser on `awdl0` (IPv6 link-local)
//! - Native AirDrop HTTPS Receiver & Sender (`owly-airdrop` + Samara `ORIGINAL_MEDIA_CAPS`)
//! - Event-driven BlueZ BLE wake-up advertiser & passive AirDrop BLE watcher
//! - Real-time progress, speed, ETA, cancellation, retry, and SQLite history persistence

use crate::ble::{self, BleWakeRegistration, BleWatcherHandle};
use crate::config::{AppConfig, RadioModePreference};
use crate::diagnostics::{self, DiagnosticReport, OperatingMode};
use crate::fallback::{FallbackEvent, FallbackInfo, FallbackServer};
use crate::helper_ipc::{
    HelperEvent, HelperLaunchOptions, HelperProcess, HelperRadioMode, run_recover,
};
use crate::history::{HistoryDirection, HistoryEntry, HistoryStatus, TransferHistory};
use crate::notify::{self, NotificationAction};
use chrono::Utc;
use owly_airdrop::driver::mdns::{Browse as MdnsBrowse, Mdns, Registration as MdnsRegistration};
use owly_airdrop::driver::receiver::{
    CancelHandle, Options as ReceiverOptions, ReceiveProgress, Receiver, ReceiverEvent, Request,
};
use owly_airdrop::driver::sender::{Event as SendEvent, Payload as SendPayload, Sender};
use owly_airdrop::driver::tls::Identity;
use owly_airdrop::proto::mdns::{
    BrowseEvent, Burst as MdnsBurst, RECEIVER_FLAGS, Service as MdnsService,
};
use owly_airdrop::proto::messages::Offer;
use owly_airdrop::proto::receiver::{Config as ReceiverConfig, ORIGINAL_MEDIA_CAPS};
use owly_airdrop::proto::sender::{Config as SenderConfig, Outcome as SendOutcome};

const AIRDROP_PORT: u16 = 8771;
use std::collections::HashMap;
use std::net::{Ipv6Addr, SocketAddrV6};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{Mutex, mpsc};
use tokio::task::JoinHandle;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AirBridgeStatus {
    Off,
    Starting,
    /// Native AirDrop active (receiving and/or discovering).
    Active {
        mode: String,
        wifi_paused: bool,
        receiving: bool,
        discovering: bool,
        timer_remaining_secs: Option<u64>,
    },
    /// Background low-power BLE listening (Wi-Fi untouched).
    ListeningBle,
    Stopping,
    Error(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransferDirection {
    Incoming,
    Outgoing,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransferState {
    PendingConfirmation,
    Active,
    Completed,
    Declined,
    Cancelled,
    Failed(String),
}

#[derive(Debug, Clone)]
pub struct IncomingRequestInfo {
    pub id: u64,
    pub sender_name: String,
    pub sender_model: String,
    pub summary_name: String,
    pub file_type: String,
    pub file_count: usize,
    pub total_bytes: u64,
    pub is_urls: bool,
    pub urls: Vec<String>,
    pub preview_icon: Option<Vec<u8>>,
}

#[derive(Debug, Clone)]
pub struct TransferProgressInfo {
    pub id: u64,
    pub direction: TransferDirection,
    pub peer_name: String,
    pub peer_model: String,
    pub summary_name: String,
    pub file_type: String,
    pub file_count: usize,
    pub transferred_bytes: u64,
    pub total_bytes: u64,
    pub speed_bps: u64,
    pub eta_seconds: Option<u64>,
    pub state: TransferState,
    pub saved_paths: Vec<PathBuf>,
    pub source_paths: Vec<PathBuf>,
    pub source_urls: Vec<String>,
    pub target_peer_id: Option<String>,
}

#[derive(Debug, Clone)]
pub struct PeerDevice {
    pub id: String,
    pub name: String,
    pub model: String,
    pub addr: SocketAddrV6,
    pub flags: u32,
}

#[derive(Debug, Clone)]
pub enum AirBridgeCommand {
    /// Start native AirDrop receiver (optionally auto-disabling after `timed_minutes`).
    StartReceiving {
        timed_minutes: Option<u32>,
        force_borrow: bool,
        direct_without_pkexec: bool,
    },
    /// Stop native AirDrop session and restore radio cleanly.
    StopSession,
    /// Discover nearby Apple devices (starts radio if needed + BLE wake advert + mDNS browse).
    StartDiscovery {
        force_borrow: bool,
        direct_without_pkexec: bool,
    },
    StopDiscovery,
    AcceptIncoming(u64),
    DeclineIncoming(u64),
    CancelTransfer(u64),
    SendFiles {
        peer_id: String,
        paths: Vec<PathBuf>,
    },
    SendUrls {
        peer_id: String,
        urls: Vec<String>,
    },
    RetryTransfer(u64),
    /// Event-driven low-power BLE background listener.
    StartBleListener,
    StopBleListener,
    /// Recover Wi-Fi / radio after an abnormal exit.
    RecoverNetwork {
        direct_without_pkexec: bool,
    },
    /// Start / Stop the separate Local Wi-Fi Fallback (Safari + QR Code).
    StartFallback,
    StopFallback,
    UpdateConfig(Box<AppConfig>),
    RefreshDiagnostics,
    ClearHistory,
}

#[derive(Debug, Clone)]
pub enum AirBridgeEvent {
    Status(AirBridgeStatus),
    Notice(String),
    Warning(String),
    Error(String),
    /// Borrow mode requires explicit user confirmation before pausing Wi-Fi.
    BorrowPermissionRequired {
        reason: String,
        current_channel: Option<u8>,
    },
    PeerDiscovered(PeerDevice),
    PeerLost(String),
    IncomingRequest(IncomingRequestInfo),
    TransferUpdated(TransferProgressInfo),
    HistoryUpdated(Vec<HistoryEntry>),
    DiagnosticsUpdated(Box<DiagnosticReport>),
    FallbackStarted(FallbackInfo),
    FallbackStopped,
    BleWakeDetected,
}

/// Active native AWDL session state held inside the engine actor.
struct ActiveSession {
    helper: HelperProcess,
    iface_index: u32,
    local_ipv6: Ipv6Addr,
    mode: String,
    wifi_paused: bool,
    announce_burst: MdnsBurst,
    identity: Identity,
    sender_id: String,
    receiving: bool,
    discovering: bool,
    receive_deadline: Option<Instant>,
    mdns_registration: Option<MdnsRegistration>,
    receiver_task: Option<JoinHandle<()>>,
    cancel_handle: Option<CancelHandle>,
    mdns_browse: Option<MdnsBrowse>,
    ble_wake: Option<BleWakeRegistration>,
    peers: HashMap<String, PeerDevice>,
}

struct PendingIncoming {
    request: Request,
    info: IncomingRequestInfo,
}

struct ActiveTransferTracker {
    info: TransferProgressInfo,
    started_at: Instant,
    abort_handle: Option<tokio::task::AbortHandle>,
}

pub struct AirBridgeEngine {
    cmd_tx: mpsc::UnboundedSender<AirBridgeCommand>,
}

impl AirBridgeEngine {
    /// Spawns the AirBridge async engine actor on the current Tokio runtime.
    pub fn spawn(config: AppConfig) -> (Self, mpsc::UnboundedReceiver<AirBridgeEvent>) {
        // Ensure rustls has its pure-Rust ring crypto provider installed once.
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();

        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let (ev_tx, ev_rx) = mpsc::unbounded_channel();

        let actor = EngineActor::new(config, cmd_tx.clone(), cmd_rx, ev_tx);
        tokio::spawn(actor.run());

        (Self { cmd_tx }, ev_rx)
    }

    pub fn send(&self, cmd: AirBridgeCommand) {
        let _ = self.cmd_tx.send(cmd);
    }

    pub fn sender(&self) -> mpsc::UnboundedSender<AirBridgeCommand> {
        self.cmd_tx.clone()
    }
}

struct EngineActor {
    config: AppConfig,
    cmd_tx: mpsc::UnboundedSender<AirBridgeCommand>,
    cmd_rx: mpsc::UnboundedReceiver<AirBridgeCommand>,
    ev_tx: mpsc::UnboundedSender<AirBridgeEvent>,
    history: Option<TransferHistory>,
    session: Option<ActiveSession>,
    helper_rx: Option<mpsc::Receiver<HelperEvent>>,
    recv_ev_rx: Option<mpsc::Receiver<ReceiverEvent>>,
    recv_prog_rx: Option<mpsc::UnboundedReceiver<ReceiveProgress>>,
    notif_action_tx: mpsc::UnboundedSender<NotificationAction>,
    notif_action_rx: mpsc::UnboundedReceiver<NotificationAction>,
    pending_incoming: HashMap<u64, PendingIncoming>,
    transfers: HashMap<u64, ActiveTransferTracker>,
    next_outgoing_id: u64,
    ble_watcher: Option<BleWatcherHandle>,
    ble_rx: Option<mpsc::Receiver<ble::ObservedBleAdvert>>,
    fallback: Option<FallbackServer>,
    fallback_rx: Option<mpsc::UnboundedReceiver<FallbackEvent>>,
}

impl EngineActor {
    fn new(
        config: AppConfig,
        cmd_tx: mpsc::UnboundedSender<AirBridgeCommand>,
        cmd_rx: mpsc::UnboundedReceiver<AirBridgeCommand>,
        ev_tx: mpsc::UnboundedSender<AirBridgeEvent>,
    ) -> Self {
        let history = TransferHistory::open_default().ok();
        let (notif_action_tx, notif_action_rx) = mpsc::unbounded_channel();
        Self {
            config,
            cmd_tx,
            cmd_rx,
            ev_tx,
            history,
            session: None,
            helper_rx: None,
            recv_ev_rx: None,
            recv_prog_rx: None,
            notif_action_tx,
            notif_action_rx,
            pending_incoming: HashMap::new(),
            transfers: HashMap::new(),
            next_outgoing_id: 100_000,
            ble_watcher: None,
            ble_rx: None,
            fallback: None,
            fallback_rx: None,
        }
    }

    async fn run(mut self) {
        self.emit_history();
        self.emit_diagnostics();

        // Only tick the 1-second timer when a timed receiving window is active!
        // When idle, zero timers wake up -> ~0% idle CPU.
        loop {
            let timer_deadline = self.session.as_ref().and_then(|s| s.receive_deadline);
            let timer_fut = async move {
                if let Some(deadline) = timer_deadline {
                    tokio::time::sleep(Duration::from_secs(1)).await;
                    Some(deadline)
                } else {
                    std::future::pending::<Option<Instant>>().await
                }
            };

            tokio::select! {
                Some(cmd) = self.cmd_rx.recv() => {
                    self.handle_command(cmd).await;
                }
                Some(ev) = recv_opt(&mut self.helper_rx) => {
                    self.handle_helper_event(ev).await;
                }
                Some(ev) = recv_opt(&mut self.recv_ev_rx) => {
                    self.handle_receiver_event(ev).await;
                }
                Some(prog) = recv_unbounded_opt(&mut self.recv_prog_rx) => {
                    self.handle_receive_progress(prog);
                }
                Some(ev) = recv_browse(&mut self.session) => {
                    self.handle_browser_event(ev).await;
                }
                Some(act) = self.notif_action_rx.recv() => {
                    match act {
                        NotificationAction::Accept(id) => self.accept_incoming(id),
                        NotificationAction::Decline(id) => self.decline_incoming(id),
                        NotificationAction::OpenFolder => notify::open_in_desktop(&self.config.download_dir),
                    }
                }
                Some(adv) = recv_opt(&mut self.ble_rx) => {
                    tracing::info!(hashes = ?adv.contact_hashes, "BLE AirDrop share-sheet trigger heard");
                    let _ = self.ev_tx.send(AirBridgeEvent::BleWakeDetected);
                }
                Some(fb) = recv_unbounded_opt(&mut self.fallback_rx) => {
                    self.handle_fallback_event(fb).await;
                }
                Some(deadline) = timer_fut => {
                    let now = Instant::now();
                    if now >= deadline {
                        let _ = self.ev_tx.send(AirBridgeEvent::Notice(
                            "10-minute receiving window ended; stopping AirDrop session.".into(),
                        ));
                        self.stop_session().await;
                    } else {
                        self.emit_active_status();
                    }
                }
                else => break,
            }
        }

        // Fail-safe cleanup on channel drop
        self.stop_session().await;
        if let Some(fb) = self.fallback.take() {
            fb.stop().await;
        }
        if let Some(w) = self.ble_watcher.take() {
            w.stop();
        }
    }

    async fn handle_command(&mut self, cmd: AirBridgeCommand) {
        match cmd {
            AirBridgeCommand::StartReceiving {
                timed_minutes,
                force_borrow,
                direct_without_pkexec,
            } => {
                self.start_receiving(timed_minutes, force_borrow, direct_without_pkexec)
                    .await;
            }
            AirBridgeCommand::StopSession => {
                self.stop_session().await;
            }
            AirBridgeCommand::StartDiscovery {
                force_borrow,
                direct_without_pkexec,
            } => {
                self.start_discovery(force_borrow, direct_without_pkexec)
                    .await;
            }
            AirBridgeCommand::StopDiscovery => {
                self.stop_discovery().await;
            }
            AirBridgeCommand::AcceptIncoming(id) => self.accept_incoming(id),
            AirBridgeCommand::DeclineIncoming(id) => self.decline_incoming(id),
            AirBridgeCommand::CancelTransfer(id) => self.cancel_transfer(id),
            AirBridgeCommand::SendFiles { peer_id, paths } => {
                self.start_outgoing(peer_id, Some(paths), None).await;
            }
            AirBridgeCommand::SendUrls { peer_id, urls } => {
                self.start_outgoing(peer_id, None, Some(urls)).await;
            }
            AirBridgeCommand::RetryTransfer(id) => {
                self.retry_transfer(id).await;
            }
            AirBridgeCommand::StartBleListener => {
                self.start_ble_listener().await;
            }
            AirBridgeCommand::StopBleListener => {
                if let Some(w) = self.ble_watcher.take() {
                    w.stop();
                }
                self.ble_rx = None;
                if self.session.is_none() {
                    let _ = self
                        .ev_tx
                        .send(AirBridgeEvent::Status(AirBridgeStatus::Off));
                }
            }
            AirBridgeCommand::RecoverNetwork {
                direct_without_pkexec,
            } => {
                let res =
                    run_recover(self.config.wifi_interface.as_deref(), direct_without_pkexec).await;
                match res {
                    Ok(msg) => {
                        let _ = self.ev_tx.send(AirBridgeEvent::Notice(msg));
                        self.emit_diagnostics();
                    }
                    Err(e) => {
                        let _ = self.ev_tx.send(AirBridgeEvent::Error(format!(
                            "Network recovery failed: {e}"
                        )));
                    }
                }
            }
            AirBridgeCommand::StartFallback => {
                self.start_fallback().await;
            }
            AirBridgeCommand::StopFallback => {
                if let Some(fb) = self.fallback.take() {
                    fb.stop().await;
                    self.fallback_rx = None;
                    let _ = self.ev_tx.send(AirBridgeEvent::FallbackStopped);
                }
            }
            AirBridgeCommand::UpdateConfig(cfg) => {
                self.config = *cfg;
                if let Err(e) = self.config.save() {
                    let _ = self.ev_tx.send(AirBridgeEvent::Warning(format!(
                        "Could not save settings: {e}"
                    )));
                }
                self.emit_diagnostics();
            }
            AirBridgeCommand::RefreshDiagnostics => {
                self.emit_diagnostics();
            }
            AirBridgeCommand::ClearHistory => {
                if let Some(db) = &self.history {
                    let _ = db.clear();
                }
                self.emit_history();
            }
        }
    }

    async fn ensure_radio_session(
        &mut self,
        force_borrow: bool,
        direct_without_pkexec: bool,
    ) -> Result<(), String> {
        if self.session.is_some() {
            return Ok(());
        }

        // Check diagnostics first so we NEVER silently disconnect Wi-Fi without permission.
        let diag = diagnostics::run_diagnostics(&self.config);
        let selected_wifi = diag
            .selected_wifi
            .as_deref()
            .and_then(|n| diag.wifi_adapters.iter().find(|a| a.interface == n));

        let requested_mode = if force_borrow {
            HelperRadioMode::Borrow
        } else {
            match self.config.radio_mode {
                RadioModePreference::SharedOnly => HelperRadioMode::Shared,
                RadioModePreference::Borrow => HelperRadioMode::Borrow,
                RadioModePreference::Auto => {
                    if diag.operating_mode == OperatingMode::SharedWifiPreserved {
                        HelperRadioMode::Shared
                    } else {
                        HelperRadioMode::Borrow
                    }
                }
            }
        };

        let will_pause_wifi = requested_mode == HelperRadioMode::Borrow
            && diag.operating_mode != OperatingMode::SecondaryUsbAdapter;

        if will_pause_wifi && !force_borrow && !self.config.allow_borrow_wifi_disconnect {
            let current_ch = selected_wifi.and_then(|w| w.current_channel);
            let reason = match current_ch {
                Some(ch) => format!(
                    "Your Wi-Fi is currently on channel {ch}, while Shared mode requires channel 6, 44, or 149. Starting Borrow mode will temporarily pause Wi-Fi during the AirDrop session and automatically restore it when done."
                ),
                None => "Borrow mode will temporarily take over the Wi-Fi radio during the AirDrop session and automatically restore your connection when done.".into(),
            };
            let _ = self.ev_tx.send(AirBridgeEvent::BorrowPermissionRequired {
                reason: reason.clone(),
                current_channel: current_ch,
            });
            return Err(reason);
        }

        let _ = self
            .ev_tx
            .send(AirBridgeEvent::Status(AirBridgeStatus::Starting));

        let launch = HelperLaunchOptions {
            wifi_interface: self.config.wifi_interface.clone(),
            mode: requested_mode,
            hostname: self.config.device_name.clone(),
            channels: self.config.borrow_channels.clone(),
            allow_untested: self.config.allow_untested_hardware,
            direct_without_pkexec,
        };

        let (mut helper, mut rx) = HelperProcess::spawn_up(&launch)
            .await
            .map_err(|e| format!("Failed to start privileged radio helper: {e}"))?;

        // Wait for HelperEvent::Up or Error (allowing time for Polkit password prompt)
        let deadline = tokio::time::sleep(Duration::from_secs(60));
        tokio::pin!(deadline);
        loop {
            tokio::select! {
                () = &mut deadline => {
                    let _ = helper.stop().await;
                    let _ = self.ev_tx.send(AirBridgeEvent::Status(AirBridgeStatus::Off));
                    return Err("Timed out waiting for AWDL radio helper (Polkit prompt or radio bring-up).".into());
                }
                msg = rx.recv() => {
                    match msg {
                        Some(HelperEvent::Notice { message }) => {
                            let _ = self.ev_tx.send(AirBridgeEvent::Notice(message));
                        }
                        Some(HelperEvent::Warning { message }) => {
                            let _ = self.ev_tx.send(AirBridgeEvent::Warning(message));
                        }
                        Some(HelperEvent::Up {
                            iface: _,
                            ifindex,
                            mac: _,
                            ipv6,
                            mode,
                            wifi_paused,
                            announce_count,
                            announce_interval_ms,
                            announce_pause_ms,
                        }) => {
                            let identity = Identity::generate()
                                .map_err(|e| format!("TLS identity generation failed: {e}"))?;
                            let sender_id = random_instance_id();
                            self.session = Some(ActiveSession {
                                helper,
                                iface_index: ifindex,
                                local_ipv6: ipv6,
                                mode,
                                wifi_paused,
                                announce_burst: MdnsBurst {
                                    count: announce_count.max(1),
                                    interval: Duration::from_millis(announce_interval_ms.max(20)),
                                    pause: Duration::from_millis(announce_pause_ms.max(250)),
                                },
                                identity,
                                sender_id,
                                receiving: false,
                                discovering: false,
                                receive_deadline: None,
                                mdns_registration: None,
                                receiver_task: None,
                                cancel_handle: None,
                                mdns_browse: None,
                                ble_wake: None,
                                peers: HashMap::new(),
                            });
                            self.helper_rx = Some(rx);
                            return Ok(());
                        }
                        Some(HelperEvent::Error { message }) => {
                            let _ = helper.stop().await;
                            let _ = self.ev_tx.send(AirBridgeEvent::Status(AirBridgeStatus::Error(message.clone())));
                            return Err(message);
                        }
                        None => {
                            let _ = helper.stop().await;
                            let _ = self.ev_tx.send(AirBridgeEvent::Status(AirBridgeStatus::Off));
                            return Err("Privileged helper exited before bringing up awdl0 (Polkit cancelled or radio unavailable).".into());
                        }
                        _ => {}
                    }
                }
            }
        }
    }

    async fn start_receiving(
        &mut self,
        timed_minutes: Option<u32>,
        force_borrow: bool,
        direct_without_pkexec: bool,
    ) {
        if let Err(e) = self
            .ensure_radio_session(force_borrow, direct_without_pkexec)
            .await
        {
            let _ = self.ev_tx.send(AirBridgeEvent::Error(e));
            return;
        }

        let Some(session) = self.session.as_mut() else {
            return;
        };

        if let Some(mins) = timed_minutes {
            session.receive_deadline =
                Some(Instant::now() + Duration::from_secs(u64::from(mins) * 60));
        } else {
            session.receive_deadline = None;
        }

        if session.receiving {
            self.emit_active_status();
            return;
        }

        if let Err(e) = tokio::fs::create_dir_all(&self.config.download_dir).await {
            let _ = self.ev_tx.send(AirBridgeEvent::Error(format!(
                "Cannot create download folder {}: {e}",
                self.config.download_dir.display()
            )));
            return;
        }

        let mut recv_cfg = ReceiverConfig::new(&self.config.device_name);
        recv_cfg.model_name = "MacBookPro18,1".into();
        if self.config.preserve_original_media {
            recv_cfg.media_capabilities = ORIGINAL_MEDIA_CAPS.to_vec();
        }
        recv_cfg.ask_timeout = Duration::from_secs(45);
        let max_bytes = self.config.max_transfer_size_gib.saturating_mul(1 << 30);
        recv_cfg.limits.max_upload_body = max_bytes;
        recv_cfg.limits.extract.max_total = max_bytes;

        let (prog_tx, prog_rx) = mpsc::unbounded_channel();
        let mut opts = ReceiverOptions::new(recv_cfg, self.config.download_dir.clone());
        opts.progress = Some(prog_tx);

        // Bind to default AirDrop port (8771) on awdl0 link-local IPv6, falling back to ephemeral if busy.
        let bind_addr = SocketAddrV6::new(session.local_ipv6, AIRDROP_PORT, 0, session.iface_index);
        let bound = match Receiver::bind(bind_addr, &session.identity, opts.clone()).await {
            Ok(ok) => Ok(ok),
            Err(_) => {
                let fallback_addr =
                    SocketAddrV6::new(session.local_ipv6, 0, 0, session.iface_index);
                Receiver::bind(fallback_addr, &session.identity, opts).await
            }
        };

        let (receiver, recv_events) = match bound {
            Ok(pair) => pair,
            Err(e) => {
                let _ = self.ev_tx.send(AirBridgeEvent::Error(format!(
                    "Failed to bind AirDrop HTTPS receiver on awdl0: {e}"
                )));
                return;
            }
        };

        let port = receiver
            .local_addr()
            .map(|a| a.port())
            .unwrap_or(AIRDROP_PORT);
        let cancel_handle = receiver.cancel_handle();
        let receiver_task = tokio::spawn(async move {
            receiver.run().await;
        });

        let instance_id = session.sender_id.clone();
        let host_label = format!("airbridge-{}", &instance_id[..6]);
        let service = MdnsService {
            instance: instance_id,
            host: host_label,
            addr: session.local_ipv6,
            port,
            flags: RECEIVER_FLAGS,
        };

        let mdns = Mdns::new(session.iface_index).with_burst(Some(session.announce_burst));
        let mdns_reg = match mdns.register(service).await {
            Ok(r) => r,
            Err(e) => {
                receiver_task.abort();
                let _ = self.ev_tx.send(AirBridgeEvent::Error(format!(
                    "Failed to register mDNS responder on awdl0: {e}"
                )));
                return;
            }
        };

        session.receiving = true;
        session.receiver_task = Some(receiver_task);
        session.mdns_registration = Some(mdns_reg);
        session.cancel_handle = Some(cancel_handle);
        self.recv_ev_rx = Some(recv_events);
        self.recv_prog_rx = Some(prog_rx);

        let _ = self.ev_tx.send(AirBridgeEvent::Notice(format!(
            "AirBridge is now visible as \"{}\" on port {} ({})",
            self.config.device_name, port, session.mode
        )));
        self.emit_active_status();
    }

    async fn start_discovery(&mut self, force_borrow: bool, direct_without_pkexec: bool) {
        if let Err(e) = self
            .ensure_radio_session(force_borrow, direct_without_pkexec)
            .await
        {
            let _ = self.ev_tx.send(AirBridgeEvent::Error(e));
            return;
        }

        let Some(session) = self.session.as_mut() else {
            return;
        };
        if session.discovering {
            self.emit_active_status();
            return;
        }

        // Start BlueZ BLE wake-up advertisement so nearby idle iPhones wake their AWDL radio!
        match BleWakeRegistration::start(self.config.bluetooth_adapter.as_deref()).await {
            Ok(reg) => session.ble_wake = Some(reg),
            Err(e) => {
                let _ = self.ev_tx.send(AirBridgeEvent::Warning(format!(
                    "BLE wake advertisement unavailable ({e}); unlocked Apple devices on AirDrop Everyone may still appear."
                )));
            }
        }

        let mdns = Mdns::new(session.iface_index);
        match mdns.browse().await {
            Ok(browse) => {
                session.mdns_browse = Some(browse);
                session.discovering = true;
                let _ = self.ev_tx.send(AirBridgeEvent::Notice(
                    "Searching for nearby Apple devices...".into(),
                ));
                self.emit_active_status();
            }
            Err(e) => {
                let _ = self.ev_tx.send(AirBridgeEvent::Error(format!(
                    "Failed to start mDNS AirDrop browser on awdl0: {e}"
                )));
            }
        }
    }

    async fn stop_discovery(&mut self) {
        if let Some(session) = self.session.as_mut() {
            session.mdns_browse = None;
            if let Some(ble) = session.ble_wake.take() {
                ble.stop().await;
            }
            session.discovering = false;
            let should_stop_all = !session.receiving;
            if should_stop_all {
                self.stop_session().await;
            } else {
                self.emit_active_status();
            }
        }
    }

    async fn stop_session(&mut self) {
        if self.session.is_none() {
            return;
        }
        let _ = self
            .ev_tx
            .send(AirBridgeEvent::Status(AirBridgeStatus::Stopping));
        self.pending_incoming.clear();
        self.recv_ev_rx = None;
        self.recv_prog_rx = None;
        self.helper_rx = None;

        if let Some(mut session) = self.session.take() {
            if let Some(reg) = session.mdns_registration.take() {
                let _ = tokio::time::timeout(Duration::from_secs(2), reg.withdraw()).await;
            }
            if let Some(t) = session.receiver_task.take() {
                t.abort();
            }
            session.mdns_browse = None;
            if let Some(ble) = session.ble_wake.take() {
                ble.stop().await;
            }
            let _ = session.helper.stop().await;
        }

        let next_status = if self.ble_watcher.is_some() {
            AirBridgeStatus::ListeningBle
        } else {
            AirBridgeStatus::Off
        };
        let _ = self.ev_tx.send(AirBridgeEvent::Status(next_status));
    }

    async fn handle_helper_event(&mut self, ev: HelperEvent) {
        match ev {
            HelperEvent::Notice { message } => {
                let _ = self.ev_tx.send(AirBridgeEvent::Notice(message));
            }
            HelperEvent::Warning { message } => {
                let _ = self.ev_tx.send(AirBridgeEvent::Warning(message));
            }
            HelperEvent::LinkLost { reason } => {
                let _ = self.ev_tx.send(AirBridgeEvent::Error(format!(
                    "AWDL radio link lost: {reason}"
                )));
                self.stop_session().await;
            }
            HelperEvent::Error { message } => {
                let _ = self.ev_tx.send(AirBridgeEvent::Error(message));
                self.stop_session().await;
            }
            HelperEvent::Down { wifi_restored } => {
                if wifi_restored {
                    let _ = self.ev_tx.send(AirBridgeEvent::Notice(
                        "Wi-Fi connection restored cleanly.".into(),
                    ));
                }
                self.stop_session().await;
            }
            _ => {}
        }
    }

    async fn handle_browser_event(&mut self, ev: BrowseEvent) {
        let Some(session) = self.session.as_mut() else {
            return;
        };
        match ev {
            BrowseEvent::Found(peer) => {
                let addr = SocketAddrV6::new(peer.addr, peer.port, 0, session.iface_index);
                let id = peer.instance.clone();
                let flags = peer.flags;
                let fallback_name = peer.host.clone();
                let sender_id = session.sender_id.clone();
                let ev_tx = self.ev_tx.clone();

                // Probe `/Discover` asynchronously to retrieve the real friendly name (e.g. "iPhone de Omnizito")
                let sender_cfg = SenderConfig::new(&self.config.device_name, sender_id);
                let peer_entry = PeerDevice {
                    id: id.clone(),
                    name: fallback_name,
                    model: "Apple Device".into(),
                    addr,
                    flags,
                };
                session.peers.insert(id.clone(), peer_entry.clone());
                let _ = ev_tx.send(AirBridgeEvent::PeerDiscovered(peer_entry));

                if let Ok(sender) = Sender::new(sender_cfg)
                    && let Ok(Some(rec)) = sender.discover(addr).await
                {
                    let updated = PeerDevice {
                        id: id.clone(),
                        name: rec.computer_name,
                        model: rec.model_name.unwrap_or_else(|| "Apple Device".into()),
                        addr,
                        flags,
                    };
                    if let Some(s) = self.session.as_mut() {
                        s.peers.insert(id, updated.clone());
                    }
                    let _ = ev_tx.send(AirBridgeEvent::PeerDiscovered(updated));
                }
            }
            BrowseEvent::Lost(instance) => {
                session.peers.remove(&instance);
                let _ = self.ev_tx.send(AirBridgeEvent::PeerLost(instance));
            }
        }
    }

    async fn handle_receiver_event(&mut self, ev: ReceiverEvent) {
        match ev {
            ReceiverEvent::Discovered { peer, request } => {
                tracing::debug!(
                    %peer,
                    sender = ?request.sender_computer_name,
                    model = ?request.sender_model_name,
                    "Apple device discovered AirBridge"
                );
            }
            ReceiverEvent::Request(req) => {
                let id = req.id;
                let sender_name = if req.ask.sender_computer_name.trim().is_empty() {
                    "Apple Device".to_string()
                } else {
                    req.ask.sender_computer_name.clone()
                };
                let sender_model = if req.ask.sender_model_name.trim().is_empty() {
                    "iPhone".to_string()
                } else {
                    req.ask.sender_model_name.clone()
                };

                let (summary_name, file_type, file_count, total_bytes, is_urls, urls) =
                    match &req.ask.offer {
                        Offer::Files(files) => {
                            let first_name = files
                                .first()
                                .map(|f| f.name.clone())
                                .unwrap_or_else(|| "Incoming file".into());
                            let first_type = files
                                .first()
                                .map(|f| friendly_uti(&f.file_type, &f.name))
                                .unwrap_or_else(|| "File".into());
                            let total: u64 = files.iter().filter_map(|f| f.size).sum();
                            (
                                first_name,
                                first_type,
                                files.len(),
                                total,
                                false,
                                Vec::new(),
                            )
                        }
                        Offer::Urls(urls) => {
                            let first = urls
                                .first()
                                .cloned()
                                .unwrap_or_else(|| "Shared Link".into());
                            (first, "URL Link".into(), urls.len(), 0, true, urls.clone())
                        }
                    };

                let info = IncomingRequestInfo {
                    id,
                    sender_name: sender_name.clone(),
                    sender_model: sender_model.clone(),
                    summary_name: summary_name.clone(),
                    file_type: file_type.clone(),
                    file_count,
                    total_bytes,
                    is_urls,
                    urls: urls.clone(),
                    preview_icon: req.ask.file_icon.clone(),
                };

                let progress = TransferProgressInfo {
                    id,
                    direction: TransferDirection::Incoming,
                    peer_name: sender_name.clone(),
                    peer_model: sender_model.clone(),
                    summary_name: summary_name.clone(),
                    file_type: file_type.clone(),
                    file_count,
                    transferred_bytes: 0,
                    total_bytes,
                    speed_bps: 0,
                    eta_seconds: None,
                    state: TransferState::PendingConfirmation,
                    saved_paths: Vec::new(),
                    source_paths: Vec::new(),
                    source_urls: urls,
                    target_peer_id: None,
                };

                self.transfers.insert(
                    id,
                    ActiveTransferTracker {
                        info: progress.clone(),
                        started_at: Instant::now(),
                        abort_handle: None,
                    },
                );
                let _ = self.ev_tx.send(AirBridgeEvent::TransferUpdated(progress));

                if !self.config.require_confirmation && !is_urls {
                    req.accept();
                    if let Some(t) = self.transfers.get_mut(&id) {
                        t.info.state = TransferState::Active;
                        t.started_at = Instant::now();
                        let _ = self
                            .ev_tx
                            .send(AirBridgeEvent::TransferUpdated(t.info.clone()));
                    }
                } else {
                    if self.config.desktop_notifications {
                        let size_human = format_bytes(total_bytes);
                        notify::send_incoming_request_notification(
                            notify::IncomingNotification {
                                transfer_id: id,
                                sender: &sender_name,
                                summary_file: &summary_name,
                                file_type: &file_type,
                                file_count,
                                total_size_human: &size_human,
                                sound: self.config.sound_effects,
                            },
                            self.notif_action_tx.clone(),
                        )
                        .await;
                    }
                    self.pending_incoming.insert(
                        id,
                        PendingIncoming {
                            request: req,
                            info: info.clone(),
                        },
                    );
                    let _ = self.ev_tx.send(AirBridgeEvent::IncomingRequest(info));
                }
            }
            ReceiverEvent::Withdrawn { id } => {
                self.pending_incoming.remove(&id);
                if let Some(t) = self.transfers.get_mut(&id) {
                    t.info.state = TransferState::Cancelled;
                    let _ = self
                        .ev_tx
                        .send(AirBridgeEvent::TransferUpdated(t.info.clone()));
                }
            }
            ReceiverEvent::Urls { id, urls } => {
                self.pending_incoming.remove(&id);
                let safe_urls: Vec<String> = urls
                    .into_iter()
                    .filter(|u| u.starts_with("https://") || u.starts_with("http://"))
                    .collect();
                if let Some(t) = self.transfers.get_mut(&id) {
                    t.info.state = TransferState::Completed;
                    t.info.source_urls = safe_urls.clone();
                    let snapshot = t.info.clone();
                    let _ = self
                        .ev_tx
                        .send(AirBridgeEvent::TransferUpdated(snapshot.clone()));
                    self.record_history(
                        &snapshot,
                        HistoryStatus::Completed,
                        None,
                        "Native AirDrop (AWDL)",
                    );
                    self.mark_hardware_verified();
                }
                if self.config.desktop_notifications && !safe_urls.is_empty() {
                    notify::send_notification(
                        "AirBridge: Link received",
                        &safe_urls.join("\n"),
                        self.config.sound_effects,
                    )
                    .await;
                }
            }
            ReceiverEvent::Received { id, paths } => {
                self.pending_incoming.remove(&id);
                if let Some(t) = self.transfers.get_mut(&id) {
                    let elapsed = t.started_at.elapsed().as_secs_f64().max(0.05);
                    let final_bytes = compute_paths_bytes(&paths).max(t.info.transferred_bytes);
                    t.info.transferred_bytes = final_bytes;
                    t.info.total_bytes = final_bytes.max(t.info.total_bytes);
                    t.info.speed_bps = (final_bytes as f64 / elapsed) as u64;
                    t.info.eta_seconds = Some(0);
                    t.info.saved_paths = paths.clone();
                    t.info.state = TransferState::Completed;
                    let summary = t.info.summary_name.clone();
                    let peer = t.info.peer_name.clone();
                    let count = paths.len();
                    let snapshot = t.info.clone();
                    let _ = self
                        .ev_tx
                        .send(AirBridgeEvent::TransferUpdated(snapshot.clone()));
                    self.record_history(
                        &snapshot,
                        HistoryStatus::Completed,
                        None,
                        "Native AirDrop (AWDL)",
                    );
                    self.mark_hardware_verified();

                    if self.config.desktop_notifications {
                        let body = if count <= 1 {
                            format!("Saved {summary} to {}", self.config.download_dir.display())
                        } else {
                            format!(
                                "Saved {count} items to {}",
                                self.config.download_dir.display()
                            )
                        };
                        notify::send_notification(
                            &format!("AirBridge: Received from {peer}"),
                            &body,
                            self.config.sound_effects,
                        )
                        .await;
                    }
                }
            }
            ReceiverEvent::Failed { id, reason } => {
                self.pending_incoming.remove(&id);
                if let Some(t) = self.transfers.get_mut(&id) {
                    let is_cancelled = reason.contains("cancelled");
                    t.info.state = if is_cancelled {
                        TransferState::Cancelled
                    } else {
                        TransferState::Failed(reason.clone())
                    };
                    let snapshot = t.info.clone();
                    let _ = self
                        .ev_tx
                        .send(AirBridgeEvent::TransferUpdated(snapshot.clone()));
                    self.record_history(
                        &snapshot,
                        if is_cancelled {
                            HistoryStatus::Cancelled
                        } else {
                            HistoryStatus::Failed
                        },
                        Some(reason),
                        "Native AirDrop (AWDL)",
                    );
                }
            }
        }
    }

    fn handle_receive_progress(&mut self, prog: ReceiveProgress) {
        if let Some(t) = self.transfers.get_mut(&prog.id) {
            t.info.state = TransferState::Active;
            t.info.transferred_bytes = prog.received;
            t.info.total_bytes = prog.total.max(prog.received);
            let elapsed = t.started_at.elapsed().as_secs_f64().max(0.05);
            let speed = (prog.received as f64 / elapsed) as u64;
            t.info.speed_bps = speed;
            t.info.eta_seconds = if speed > 0 && t.info.total_bytes > prog.received {
                Some((t.info.total_bytes - prog.received) / speed)
            } else {
                Some(0)
            };
            let _ = self
                .ev_tx
                .send(AirBridgeEvent::TransferUpdated(t.info.clone()));
        }
    }

    fn accept_incoming(&mut self, id: u64) {
        if let Some(pending) = self.pending_incoming.remove(&id) {
            pending.request.accept();
            if let Some(t) = self.transfers.get_mut(&id) {
                t.info.state = TransferState::Active;
                t.started_at = Instant::now();
                let _ = self
                    .ev_tx
                    .send(AirBridgeEvent::TransferUpdated(t.info.clone()));
            }
            let _ = self.ev_tx.send(AirBridgeEvent::Notice(format!(
                "Accepted transfer from {}",
                pending.info.sender_name
            )));
        }
    }

    fn decline_incoming(&mut self, id: u64) {
        if let Some(pending) = self.pending_incoming.remove(&id) {
            pending.request.decline();
            if let Some(t) = self.transfers.get_mut(&id) {
                t.info.state = TransferState::Declined;
                let snapshot = t.info.clone();
                let _ = self
                    .ev_tx
                    .send(AirBridgeEvent::TransferUpdated(snapshot.clone()));
                self.record_history(
                    &snapshot,
                    HistoryStatus::Declined,
                    Some("Declined by user".into()),
                    "Native AirDrop (AWDL)",
                );
            }
        }
    }

    fn cancel_transfer(&mut self, id: u64) {
        if let Some(pending) = self.pending_incoming.remove(&id) {
            pending.request.decline();
        }
        if let Some(session) = &self.session
            && let Some(cancel) = &session.cancel_handle
        {
            cancel.cancel(id);
        }
        if let Some(t) = self.transfers.get_mut(&id) {
            if let Some(abort) = t.abort_handle.take() {
                abort.abort();
            }
            t.info.state = TransferState::Cancelled;
            let snapshot = t.info.clone();
            let _ = self
                .ev_tx
                .send(AirBridgeEvent::TransferUpdated(snapshot.clone()));
            self.record_history(
                &snapshot,
                HistoryStatus::Cancelled,
                Some("Cancelled by user".into()),
                "Native AirDrop (AWDL)",
            );
        }
    }

    async fn start_outgoing(
        &mut self,
        peer_id: String,
        paths: Option<Vec<PathBuf>>,
        urls: Option<Vec<String>>,
    ) {
        let peer = self
            .session
            .as_ref()
            .and_then(|s| s.peers.get(&peer_id).cloned());
        let Some(peer) = peer else {
            let _ = self.ev_tx.send(AirBridgeEvent::Error(
                "Selected Apple device is no longer available. Refresh discovery and try again."
                    .into(),
            ));
            return;
        };

        let id = self.next_outgoing_id;
        self.next_outgoing_id += 1;

        let (payload, summary_name, file_type, file_count, total_bytes, src_paths, src_urls) =
            if let Some(paths) = paths {
                let first_name = paths
                    .first()
                    .and_then(|p| p.file_name())
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| "File".into());
                let first_type = paths
                    .first()
                    .map(|p| friendly_uti("", &p.to_string_lossy()))
                    .unwrap_or_else(|| "File".into());
                let total = compute_paths_bytes(&paths);
                let count = paths.len();
                (
                    SendPayload::Files(paths.clone()),
                    first_name,
                    first_type,
                    count,
                    total,
                    paths,
                    Vec::new(),
                )
            } else if let Some(urls) = urls {
                let first = urls.first().cloned().unwrap_or_else(|| "Link".into());
                let count = urls.len();
                (
                    SendPayload::Urls(urls.clone()),
                    first,
                    "URL Link".into(),
                    count,
                    0,
                    Vec::new(),
                    urls,
                )
            } else {
                return;
            };

        let info = TransferProgressInfo {
            id,
            direction: TransferDirection::Outgoing,
            peer_name: peer.name.clone(),
            peer_model: peer.model.clone(),
            summary_name: summary_name.clone(),
            file_type,
            file_count,
            transferred_bytes: 0,
            total_bytes,
            speed_bps: 0,
            eta_seconds: None,
            state: TransferState::PendingConfirmation,
            saved_paths: Vec::new(),
            source_paths: src_paths,
            source_urls: src_urls,
            target_peer_id: Some(peer_id),
        };

        let sender_id = self
            .session
            .as_ref()
            .map(|s| s.sender_id.clone())
            .unwrap_or_else(random_instance_id);
        let sender_cfg = SenderConfig::new(&self.config.device_name, sender_id);
        let ev_tx = self.ev_tx.clone();
        let notify_enabled = self.config.desktop_notifications;
        let sound_enabled = self.config.sound_effects;
        let info_shared = Arc::new(Mutex::new(info.clone()));
        let info_for_task = info_shared.clone();
        let started_at = Instant::now();
        let cmd_tx = self.cmd_tx.clone();
        let _ = cmd_tx;

        let handle = tokio::spawn(async move {
            let sender = match Sender::new(sender_cfg) {
                Ok(s) => s,
                Err(e) => {
                    let mut guard = info_for_task.lock().await;
                    guard.state = TransferState::Failed(e.to_string());
                    let _ = ev_tx.send(AirBridgeEvent::TransferUpdated(guard.clone()));
                    return;
                }
            };

            let (send_ev_tx, mut send_ev_rx) = mpsc::unbounded_channel();
            let ev_tx_prog = ev_tx.clone();
            let info_prog = info_for_task.clone();
            let prog_task = tokio::spawn(async move {
                let mut last = Instant::now();
                let mut upload_start = Instant::now();
                while let Some(se) = send_ev_rx.recv().await {
                    match se {
                        SendEvent::Accepted => {
                            upload_start = Instant::now();
                            let mut g = info_prog.lock().await;
                            g.state = TransferState::Active;
                            let _ = ev_tx_prog.send(AirBridgeEvent::TransferUpdated(g.clone()));
                        }
                        SendEvent::Progress(p) => {
                            let now = Instant::now();
                            if now.duration_since(last) >= Duration::from_millis(200)
                                || p.sent >= p.total
                            {
                                last = now;
                                let elapsed = upload_start.elapsed().as_secs_f64().max(0.05);
                                let speed = (p.sent as f64 / elapsed) as u64;
                                let mut g = info_prog.lock().await;
                                g.state = TransferState::Active;
                                g.transferred_bytes = p.sent;
                                g.total_bytes = p.total.max(p.sent);
                                g.speed_bps = speed;
                                g.eta_seconds = if speed > 0 && g.total_bytes > p.sent {
                                    Some((g.total_bytes - p.sent) / speed)
                                } else {
                                    Some(0)
                                };
                                let _ = ev_tx_prog.send(AirBridgeEvent::TransferUpdated(g.clone()));
                            }
                        }
                    }
                }
            });

            let result = sender
                .send(peer.addr, &payload, peer.flags, Some(send_ev_tx))
                .await;
            let _ = prog_task.await;

            let mut guard = info_for_task.lock().await;
            let (hist_status, err_msg) = match result {
                Ok(SendOutcome::Delivered) => {
                    let elapsed = started_at.elapsed().as_secs_f64().max(0.05);
                    guard.transferred_bytes = guard.total_bytes;
                    guard.speed_bps = (guard.total_bytes as f64 / elapsed) as u64;
                    guard.eta_seconds = Some(0);
                    guard.state = TransferState::Completed;
                    if notify_enabled {
                        notify::send_notification(
                            &format!("AirBridge: Sent to {}", peer.name),
                            &format!("Delivered {summary_name}"),
                            sound_enabled,
                        )
                        .await;
                    }
                    (HistoryStatus::Completed, None)
                }
                Ok(SendOutcome::Declined) => {
                    guard.state = TransferState::Declined;
                    (
                        HistoryStatus::Declined,
                        Some("Declined on Apple device".into()),
                    )
                }
                Ok(SendOutcome::Failed(msg)) => {
                    guard.state = TransferState::Failed(msg.clone());
                    (HistoryStatus::Failed, Some(msg))
                }
                Err(e) => {
                    let msg = e.to_string();
                    guard.state = TransferState::Failed(msg.clone());
                    (HistoryStatus::Failed, Some(msg))
                }
            };
            let snapshot = guard.clone();
            let _ = ev_tx.send(AirBridgeEvent::TransferUpdated(snapshot.clone()));

            if let Ok(db) = TransferHistory::open_default() {
                let _ = db.insert(&HistoryEntry {
                    id: 0,
                    direction: HistoryDirection::Outgoing,
                    peer_name: snapshot.peer_name,
                    peer_model: snapshot.peer_model,
                    summary_name: snapshot.summary_name,
                    file_type: snapshot.file_type,
                    file_count: snapshot.file_count as u32,
                    total_bytes: snapshot.total_bytes,
                    avg_speed_bps: snapshot.speed_bps,
                    status: hist_status,
                    saved_paths: snapshot.source_paths,
                    error_message: err_msg,
                    transport: "Native AirDrop (AWDL)".into(),
                    timestamp: Utc::now(),
                });
                if let Ok(list) = db.list_recent(100) {
                    let _ = ev_tx.send(AirBridgeEvent::HistoryUpdated(list));
                }
            }
        });

        self.transfers.insert(
            id,
            ActiveTransferTracker {
                info: info.clone(),
                started_at,
                abort_handle: Some(handle.abort_handle()),
            },
        );
        let _ = self.ev_tx.send(AirBridgeEvent::TransferUpdated(info));
    }

    async fn retry_transfer(&mut self, id: u64) {
        let clone_opt = self.transfers.get(&id).map(|t| t.info.clone());
        let Some(prev) = clone_opt else { return };
        if prev.direction != TransferDirection::Outgoing {
            return;
        }
        let Some(peer_id) = prev.target_peer_id else {
            return;
        };
        if !prev.source_paths.is_empty() {
            self.start_outgoing(peer_id, Some(prev.source_paths), None)
                .await;
        } else if !prev.source_urls.is_empty() {
            self.start_outgoing(peer_id, None, Some(prev.source_urls))
                .await;
        }
    }

    async fn start_ble_listener(&mut self) {
        if self.ble_watcher.is_some() {
            return;
        }
        match ble::start_ble_airdrop_watcher(self.config.bluetooth_adapter.clone()).await {
            Ok((handle, rx)) => {
                self.ble_watcher = Some(handle);
                self.ble_rx = Some(rx);
                if self.session.is_none() {
                    let _ = self
                        .ev_tx
                        .send(AirBridgeEvent::Status(AirBridgeStatus::ListeningBle));
                }
                let _ = self.ev_tx.send(AirBridgeEvent::Notice(
                    "Event-driven BLE listener active (Wi-Fi untouched).".into(),
                ));
            }
            Err(e) => {
                let _ = self.ev_tx.send(AirBridgeEvent::Error(format!(
                    "Could not start BlueZ BLE listener: {e}"
                )));
            }
        }
    }

    async fn start_fallback(&mut self) {
        if let Some(fb) = &self.fallback {
            let _ = self
                .ev_tx
                .send(AirBridgeEvent::FallbackStarted(fb.info.clone()));
            return;
        }
        let max_bytes = self.config.max_transfer_size_gib.saturating_mul(1 << 30);
        match FallbackServer::start(
            self.config.download_dir.clone(),
            self.config.device_name.clone(),
            max_bytes,
            0,
        )
        .await
        {
            Ok((server, rx)) => {
                let info = server.info.clone();
                self.fallback = Some(server);
                self.fallback_rx = Some(rx);
                let _ = self.ev_tx.send(AirBridgeEvent::FallbackStarted(info));
            }
            Err(e) => {
                let _ = self.ev_tx.send(AirBridgeEvent::Error(format!(
                    "Failed to start Local Wi-Fi Fallback server: {e}"
                )));
            }
        }
    }

    async fn handle_fallback_event(&mut self, ev: FallbackEvent) {
        match ev {
            FallbackEvent::FileReceived {
                file_name,
                saved_path,
                bytes,
                remote_ip,
            } => {
                let info = TransferProgressInfo {
                    id: self.next_outgoing_id,
                    direction: TransferDirection::Incoming,
                    peer_name: format!("Safari ({remote_ip})"),
                    peer_model: "Local Wi-Fi Fallback".into(),
                    summary_name: file_name.clone(),
                    file_type: friendly_uti("", &file_name),
                    file_count: 1,
                    transferred_bytes: bytes,
                    total_bytes: bytes,
                    speed_bps: 0,
                    eta_seconds: Some(0),
                    state: TransferState::Completed,
                    saved_paths: vec![saved_path],
                    source_paths: Vec::new(),
                    source_urls: Vec::new(),
                    target_peer_id: None,
                };
                self.next_outgoing_id += 1;
                self.record_history(
                    &info,
                    HistoryStatus::Completed,
                    None,
                    "Local Wi-Fi Fallback (Safari/QR)",
                );
                let _ = self.ev_tx.send(AirBridgeEvent::TransferUpdated(info));
                if self.config.desktop_notifications {
                    notify::send_notification(
                        "AirBridge (Local Wi-Fi Fallback)",
                        &format!("Saved {file_name} ({})", format_bytes(bytes)),
                        self.config.sound_effects,
                    )
                    .await;
                }
            }
            FallbackEvent::Error(e) => {
                let _ = self.ev_tx.send(AirBridgeEvent::Warning(format!(
                    "Fallback upload error: {e}"
                )));
            }
        }
    }

    fn emit_active_status(&self) {
        if let Some(s) = &self.session {
            let rem = s
                .receive_deadline
                .map(|d| d.saturating_duration_since(Instant::now()).as_secs());
            let _ = self
                .ev_tx
                .send(AirBridgeEvent::Status(AirBridgeStatus::Active {
                    mode: s.mode.clone(),
                    wifi_paused: s.wifi_paused,
                    receiving: s.receiving,
                    discovering: s.discovering,
                    timer_remaining_secs: rem,
                }));
        }
    }

    fn emit_history(&self) {
        if let Some(db) = &self.history
            && let Ok(list) = db.list_recent(100)
        {
            let _ = self.ev_tx.send(AirBridgeEvent::HistoryUpdated(list));
        }
    }

    fn emit_diagnostics(&self) {
        let report = diagnostics::run_diagnostics(&self.config);
        let _ = self
            .ev_tx
            .send(AirBridgeEvent::DiagnosticsUpdated(Box::new(report)));
    }

    fn record_history(
        &self,
        info: &TransferProgressInfo,
        status: HistoryStatus,
        error_message: Option<String>,
        transport: &str,
    ) {
        if let Some(db) = &self.history {
            let entry = HistoryEntry {
                id: 0,
                direction: match info.direction {
                    TransferDirection::Incoming => HistoryDirection::Incoming,
                    TransferDirection::Outgoing => HistoryDirection::Outgoing,
                },
                peer_name: info.peer_name.clone(),
                peer_model: info.peer_model.clone(),
                summary_name: info.summary_name.clone(),
                file_type: info.file_type.clone(),
                file_count: info.file_count as u32,
                total_bytes: info.total_bytes,
                avg_speed_bps: info.speed_bps,
                status,
                saved_paths: info.saved_paths.clone(),
                error_message,
                transport: transport.into(),
                timestamp: Utc::now(),
            };
            let _ = db.insert(&entry);
            self.emit_history();
        }
    }

    fn mark_hardware_verified(&mut self) {
        let diag = diagnostics::run_diagnostics(&self.config);
        if let Some(fp) = diag.hardware_fingerprint
            && self.config.verified_hardware_fingerprint.as_deref() != Some(fp.as_str())
        {
            self.config.verified_hardware_fingerprint = Some(fp);
            self.config.last_verified_transfer_utc = Some(Utc::now().to_rfc3339());
            let _ = self.config.save();
            self.emit_diagnostics();
        }
    }
}

async fn recv_opt<T>(rx: &mut Option<mpsc::Receiver<T>>) -> Option<T> {
    match rx.as_mut() {
        Some(r) => r.recv().await,
        None => std::future::pending().await,
    }
}

async fn recv_browse(session: &mut Option<ActiveSession>) -> Option<BrowseEvent> {
    match session.as_mut().and_then(|s| s.mdns_browse.as_mut()) {
        Some(b) => b.events.recv().await,
        None => std::future::pending().await,
    }
}

async fn recv_unbounded_opt<T>(rx: &mut Option<mpsc::UnboundedReceiver<T>>) -> Option<T> {
    match rx.as_mut() {
        Some(r) => r.recv().await,
        None => std::future::pending().await,
    }
}

fn random_instance_id() -> String {
    use rand::Rng;
    let mut rng = rand::rng();
    let bytes: [u8; 6] = rng.random();
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn compute_paths_bytes(paths: &[PathBuf]) -> u64 {
    paths
        .iter()
        .map(|p| std::fs::metadata(p).map(|m| m.len()).unwrap_or(0))
        .sum()
}

pub fn format_bytes(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = KIB * 1024.0;
    const GIB: f64 = MIB * 1024.0;
    let b = bytes as f64;
    if b >= GIB {
        format!("{:.2} GB", b / GIB)
    } else if b >= MIB {
        format!("{:.1} MB", b / MIB)
    } else if b >= KIB {
        format!("{:.1} KB", b / KIB)
    } else {
        format!("{bytes} B")
    }
}

pub fn friendly_uti(uti: &str, name: &str) -> String {
    let lower_uti = uti.to_ascii_lowercase();
    let ext = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    if lower_uti.contains("heic") || lower_uti.contains("heif") || ext == "heic" || ext == "heif" {
        "HEIC Photo".into()
    } else if lower_uti.contains("jpeg") || ext == "jpg" || ext == "jpeg" {
        "JPEG Photo".into()
    } else if lower_uti.contains("png") || ext == "png" {
        "PNG Image".into()
    } else if lower_uti.contains("quicktime")
        || lower_uti.contains("movie")
        || ext == "mov"
        || ext == "mp4"
    {
        "Video".into()
    } else if lower_uti.contains("pdf") || ext == "pdf" {
        "PDF Document".into()
    } else if lower_uti.contains("zip") || ext == "zip" {
        "ZIP Archive".into()
    } else if lower_uti.contains("audio")
        || matches!(ext.as_str(), "mp3" | "m4a" | "wav" | "flac" | "aac")
    {
        "Audio".into()
    } else if lower_uti.contains("folder") {
        "Folder".into()
    } else if !ext.is_empty() && ext.len() <= 6 && ext != name.to_ascii_lowercase() {
        format!("{} File", ext.to_ascii_uppercase())
    } else {
        "File".into()
    }
}
