//! Main Iced 0.14 Liquid Glass desktop application and multi-view UI for AirBridge.

use crate::icons;
use crate::ipc::{self, IpcRequest};
use crate::theme::{self, Palette};
use crate::tray::{self, AirBridgeTray, TrayAction};
use crate::widgets::{QrMatrix, RadarOrb};
use airbridge_core::config::{AppConfig, RadioModePreference, ThemeMode, default_download_dir};
use airbridge_core::diagnostics::{CompatibilityState, DiagnosticReport};
use airbridge_core::engine::{
    AirBridgeCommand, AirBridgeEngine, AirBridgeEvent, AirBridgeStatus, IncomingRequestInfo,
    PeerDevice, TransferDirection, TransferProgressInfo, TransferState, format_bytes,
};
use airbridge_core::fallback::FallbackInfo;
use airbridge_core::history::{HistoryDirection, HistoryEntry, HistoryStatus};
use airbridge_core::notify;
use iced::alignment::{Horizontal, Vertical};
use iced::widget::{
    Canvas, Space, button, column, container, pick_list, progress_bar, row, rule, scrollable, text,
    text_input, toggler,
};
use iced::{Alignment, Color, Element, Length, Size, Subscription, Task, Theme, window};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::mpsc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Home,
    Transfers,
    Diagnostics,
    Fallback,
    Settings,
}

#[derive(Debug, Clone)]
pub struct LaunchOptions {
    pub start_minimized: bool,
    pub open_settings: bool,
    pub initial_send_paths: Vec<PathBuf>,
}

#[derive(Debug, Clone)]
pub enum Message {
    WindowOpened(window::Id),
    WindowCloseRequested(window::Id),
    FileDropped(PathBuf),
    Navigate(Page),
    // AirDrop controls
    ToggleReceiving,
    EnableFor10Minutes,
    ToggleDiscovery,
    ApproveBorrowAndStart,
    DismissBorrowPrompt,
    PickFilesToSend,
    FilesPicked(Vec<PathBuf>),
    ClearStagedFiles,
    SendStagedToPeer(String),
    UrlInputChanged(String),
    SendUrlToPeer(String),
    AcceptIncoming(u64),
    DeclineIncoming(u64),
    CancelTransfer(u64),
    RetryTransfer(u64),
    // Transfers & history
    OpenPath(PathBuf),
    OpenDownloadsFolder,
    ClearHistory,
    // Diagnostics & recovery
    RefreshDiagnostics,
    RecoverNetwork,
    // Local Wi-Fi fallback (Safari + QR)
    ToggleFallback,
    // Settings
    DeviceNameChanged(String),
    SaveDeviceName,
    PickDownloadDir,
    DownloadDirPicked(Option<PathBuf>),
    ResetDownloadDir,
    ToggleStartup(bool),
    ToggleStartMinimized(bool),
    ToggleMinimizeToTray(bool),
    ToggleNotifications(bool),
    ToggleSoundEffects(bool),
    SetTheme(ThemeMode),
    SelectBluetoothAdapter(String),
    SelectWifiAdapter(String),
    SelectRadioMode(String),
    ToggleAllowBorrow(bool),
    ToggleRequireConfirmation(bool),
    TogglePreserveMedia(bool),
    ToggleAllowUntested(bool),
    ToggleBleListener(bool),
    MaxSizeChanged(String),
    // Async events
    EngineEvent(Box<AirBridgeEvent>),
    TrayAction(TrayAction),
    IpcRequest(IpcRequest),
    AnimationTick,
    DismissBanner,
}

struct SharedEventStreams {
    engine_rx: Mutex<Option<mpsc::UnboundedReceiver<AirBridgeEvent>>>,
    tray_rx: Mutex<Option<mpsc::UnboundedReceiver<TrayAction>>>,
    ipc_rx: Mutex<Option<mpsc::UnboundedReceiver<IpcRequest>>>,
}

#[derive(Clone)]
struct StreamHandle(Arc<SharedEventStreams>);

impl std::hash::Hash for StreamHandle {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        Arc::as_ptr(&self.0).hash(state);
    }
}

fn backend_event_stream(
    handle: &StreamHandle,
) -> impl iced::futures::Stream<Item = Message> + use<> {
    let s = handle.0.clone();
    iced::stream::channel::<Message>(64, async move |mut output| {
        let mut engine_rx = s.engine_rx.lock().ok().and_then(|mut g| g.take());
        let mut tray_rx = s.tray_rx.lock().ok().and_then(|mut g| g.take());
        let mut ipc_rx = s.ipc_rx.lock().ok().and_then(|mut g| g.take());

        loop {
            tokio::select! {
                Some(ev) = recv_unbounded(&mut engine_rx) => {
                    let _ = output.try_send(Message::EngineEvent(Box::new(ev)));
                }
                Some(act) = recv_unbounded(&mut tray_rx) => {
                    let _ = output.try_send(Message::TrayAction(act));
                }
                Some(req) = recv_unbounded(&mut ipc_rx) => {
                    let _ = output.try_send(Message::IpcRequest(req));
                }
                else => break,
            }
        }
        std::future::pending::<()>().await;
    })
}

pub struct AirBridgeApp {
    config: AppConfig,
    engine: AirBridgeEngine,
    tray_handle: Arc<Mutex<Option<ksni::Handle<AirBridgeTray>>>>,
    streams: Arc<SharedEventStreams>,
    window_id: Option<window::Id>,
    page: Page,
    status: AirBridgeStatus,
    diagnostics: Option<DiagnosticReport>,
    peers: BTreeMap<String, PeerDevice>,
    pending_requests: Vec<IncomingRequestInfo>,
    active_transfers: BTreeMap<u64, TransferProgressInfo>,
    history: Vec<HistoryEntry>,
    staged_files: Vec<PathBuf>,
    url_input: String,
    fallback_info: Option<FallbackInfo>,
    borrow_prompt: Option<String>,
    pending_borrow_action: Option<PendingBorrowAction>,
    banner: Option<(BannerKind, String)>,
    radar_phase: f32,
    max_size_input: String,
}

#[derive(Debug, Clone, Copy)]
enum PendingBorrowAction {
    Receive { timed_minutes: Option<u32> },
    Discover,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BannerKind {
    Info,
    Warning,
    Error,
}

impl AirBridgeApp {
    pub fn boot(launch: LaunchOptions) -> (Self, Task<Message>) {
        let config = AppConfig::load();
        let max_size_input = config.max_transfer_size_gib.to_string();
        let (engine, engine_rx) = AirBridgeEngine::spawn(config.clone());

        let (tray_tx, tray_rx) = mpsc::unbounded_channel();
        let tray_handle: Arc<Mutex<Option<ksni::Handle<AirBridgeTray>>>> =
            Arc::new(Mutex::new(None));
        let tray_slot = tray_handle.clone();
        tokio::spawn(async move {
            let handle = tray::spawn_tray(tray_tx).await;
            if let Ok(mut guard) = tray_slot.lock() {
                *guard = handle;
            }
        });

        let ipc_rx = ipc::spawn_ipc_listener();

        if config.ble_background_listener {
            engine.send(AirBridgeCommand::StartBleListener);
        }

        let start_minimized = launch.start_minimized || config.start_minimized;
        let has_initial_files = !launch.initial_send_paths.is_empty();
        let page = if launch.open_settings {
            Page::Settings
        } else {
            Page::Home
        };

        let mut app = Self {
            config,
            engine,
            tray_handle,
            streams: Arc::new(SharedEventStreams {
                engine_rx: Mutex::new(Some(engine_rx)),
                tray_rx: Mutex::new(Some(tray_rx)),
                ipc_rx: Mutex::new(Some(ipc_rx)),
            }),
            window_id: None,
            page,
            status: AirBridgeStatus::Off,
            diagnostics: None,
            peers: BTreeMap::new(),
            pending_requests: Vec::new(),
            active_transfers: BTreeMap::new(),
            history: Vec::new(),
            staged_files: launch.initial_send_paths,
            url_input: String::new(),
            fallback_info: None,
            borrow_prompt: None,
            pending_borrow_action: None,
            banner: None,
            radar_phase: 0.0,
            max_size_input,
        };

        if has_initial_files {
            app.engine.send(AirBridgeCommand::StartDiscovery {
                force_borrow: false,
                direct_without_pkexec: false,
            });
        }

        let open_task = if start_minimized && !has_initial_files && !launch.open_settings {
            Task::none()
        } else {
            app.open_main_window()
        };

        (app, open_task)
    }

    fn main_window_settings() -> window::Settings {
        window::Settings {
            size: Size::new(1040.0, 700.0),
            min_size: Some(Size::new(820.0, 560.0)),
            transparent: true,
            blur: true,
            decorations: true,
            exit_on_close_request: false,
            platform_specific: window::settings::PlatformSpecific {
                application_id: "airbridge".into(),
                ..Default::default()
            },
            ..window::Settings::default()
        }
    }

    fn open_main_window(&mut self) -> Task<Message> {
        if let Some(id) = self.window_id {
            window::gain_focus(id)
        } else {
            let (id, task) = window::open(Self::main_window_settings());
            self.window_id = Some(id);
            task.map(Message::WindowOpened)
        }
    }

    pub fn title(&self, _window: window::Id) -> String {
        format!("AirBridge — {}", self.config.device_name)
    }

    pub fn theme(&self, _window: window::Id) -> Theme {
        theme::iced_theme(self.config.theme)
    }

    pub fn style(&self, _theme: &Theme) -> iced::theme::Style {
        let p = Palette::for_mode(self.config.theme);
        iced::theme::Style {
            background_color: Color::TRANSPARENT,
            text_color: p.text_primary,
        }
    }

    fn is_active(&self) -> bool {
        matches!(
            self.status,
            AirBridgeStatus::Active { .. } | AirBridgeStatus::Starting
        )
    }

    fn sync_tray(&self) {
        let active = matches!(self.status, AirBridgeStatus::Active { .. });
        let status_line = match &self.status {
            AirBridgeStatus::Off => format!("AirBridge ({}) — Idle", self.config.device_name),
            AirBridgeStatus::Starting => "AirBridge — Starting AWDL radio...".into(),
            AirBridgeStatus::Stopping => "AirBridge — Restoring radio...".into(),
            AirBridgeStatus::ListeningBle => {
                format!(
                    "AirBridge ({}) — BLE Listener Active",
                    self.config.device_name
                )
            }
            AirBridgeStatus::Error(e) => format!("AirBridge — Error: {e}"),
            AirBridgeStatus::Active {
                mode,
                timer_remaining_secs,
                ..
            } => {
                if let Some(secs) = timer_remaining_secs {
                    format!(
                        "AirBridge ({}) — {} ({}:{:02} left)",
                        self.config.device_name,
                        mode,
                        secs / 60,
                        secs % 60
                    )
                } else {
                    format!("AirBridge ({}) — {}", self.config.device_name, mode)
                }
            }
        };

        if let Ok(guard) = self.tray_handle.lock()
            && let Some(handle) = guard.as_ref().cloned()
        {
            tokio::spawn(async move {
                handle
                    .update(move |t| {
                        t.active = active;
                        t.status_line = status_line;
                    })
                    .await;
            });
        }
    }

    pub fn subscription(&self) -> Subscription<Message> {
        let backend_sub =
            Subscription::run_with(StreamHandle(self.streams.clone()), backend_event_stream);

        let close_sub = window::close_requests().map(Message::WindowCloseRequested);

        let drop_sub = iced::event::listen_with(|event, _status, _id| match event {
            iced::Event::Window(window::Event::FileDropped(path)) => {
                Some(Message::FileDropped(path))
            }
            _ => None,
        });

        // Zero animation ticks when idle, off Home, or minimized to tray -> near-zero idle CPU!
        let anim_sub = if self.window_id.is_some() && self.is_active() && self.page == Page::Home {
            iced::time::every(Duration::from_millis(120)).map(|_| Message::AnimationTick)
        } else {
            Subscription::none()
        };

        Subscription::batch([backend_sub, close_sub, drop_sub, anim_sub])
    }

    pub fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::WindowOpened(id) => {
                self.window_id = Some(id);
                Task::none()
            }
            Message::WindowCloseRequested(id) => {
                if self.config.minimize_to_tray {
                    self.window_id = None;
                    window::close(id)
                } else {
                    self.engine.send(AirBridgeCommand::StopSession);
                    self.engine.send(AirBridgeCommand::StopFallback);
                    iced::exit()
                }
            }
            Message::FileDropped(path) => {
                if !self.staged_files.contains(&path) {
                    self.staged_files.push(path);
                }
                self.page = Page::Home;
                if !matches!(
                    self.status,
                    AirBridgeStatus::Active {
                        discovering: true,
                        ..
                    }
                ) {
                    self.pending_borrow_action = Some(PendingBorrowAction::Discover);
                    self.engine.send(AirBridgeCommand::StartDiscovery {
                        force_borrow: false,
                        direct_without_pkexec: false,
                    });
                }
                Task::none()
            }
            Message::Navigate(p) => {
                self.page = p;
                if p == Page::Diagnostics {
                    self.engine.send(AirBridgeCommand::RefreshDiagnostics);
                }
                Task::none()
            }
            Message::ToggleReceiving => {
                if self.is_active() {
                    self.peers.clear();
                    self.pending_requests.clear();
                    self.engine.send(AirBridgeCommand::StopSession);
                } else {
                    self.borrow_prompt = None;
                    self.pending_borrow_action = Some(PendingBorrowAction::Receive {
                        timed_minutes: None,
                    });
                    self.engine.send(AirBridgeCommand::StartReceiving {
                        timed_minutes: None,
                        force_borrow: false,
                        direct_without_pkexec: false,
                    });
                }
                Task::none()
            }
            Message::EnableFor10Minutes => {
                self.borrow_prompt = None;
                self.pending_borrow_action = Some(PendingBorrowAction::Receive {
                    timed_minutes: Some(10),
                });
                self.engine.send(AirBridgeCommand::StartReceiving {
                    timed_minutes: Some(10),
                    force_borrow: false,
                    direct_without_pkexec: false,
                });
                Task::none()
            }
            Message::ToggleDiscovery => {
                if matches!(
                    self.status,
                    AirBridgeStatus::Active {
                        discovering: true,
                        ..
                    }
                ) {
                    self.peers.clear();
                    self.engine.send(AirBridgeCommand::StopDiscovery);
                } else {
                    self.borrow_prompt = None;
                    self.pending_borrow_action = Some(PendingBorrowAction::Discover);
                    self.engine.send(AirBridgeCommand::StartDiscovery {
                        force_borrow: false,
                        direct_without_pkexec: false,
                    });
                }
                Task::none()
            }
            Message::ApproveBorrowAndStart => {
                self.borrow_prompt = None;
                match self
                    .pending_borrow_action
                    .take()
                    .unwrap_or(PendingBorrowAction::Receive {
                        timed_minutes: None,
                    }) {
                    PendingBorrowAction::Receive { timed_minutes } => {
                        self.engine.send(AirBridgeCommand::StartReceiving {
                            timed_minutes,
                            force_borrow: true,
                            direct_without_pkexec: false,
                        });
                    }
                    PendingBorrowAction::Discover => {
                        self.engine.send(AirBridgeCommand::StartDiscovery {
                            force_borrow: true,
                            direct_without_pkexec: false,
                        });
                    }
                }
                Task::none()
            }
            Message::DismissBorrowPrompt => {
                self.borrow_prompt = None;
                self.pending_borrow_action = None;
                Task::none()
            }
            Message::PickFilesToSend => Task::perform(
                async {
                    rfd::AsyncFileDialog::new()
                        .set_title("Select files to send with AirBridge")
                        .pick_files()
                        .await
                        .map(|list| list.into_iter().map(|h| h.path().to_path_buf()).collect())
                        .unwrap_or_default()
                },
                Message::FilesPicked,
            ),
            Message::FilesPicked(paths) => {
                if !paths.is_empty() {
                    for p in paths {
                        if !self.staged_files.contains(&p) {
                            self.staged_files.push(p);
                        }
                    }
                    self.page = Page::Home;
                    self.pending_borrow_action = Some(PendingBorrowAction::Discover);
                    self.engine.send(AirBridgeCommand::StartDiscovery {
                        force_borrow: false,
                        direct_without_pkexec: false,
                    });
                }
                Task::none()
            }
            Message::ClearStagedFiles => {
                self.staged_files.clear();
                Task::none()
            }
            Message::SendStagedToPeer(peer_id) => {
                if !self.staged_files.is_empty() {
                    let paths = self.staged_files.clone();
                    self.engine
                        .send(AirBridgeCommand::SendFiles { peer_id, paths });
                    self.staged_files.clear();
                    self.page = Page::Transfers;
                }
                Task::none()
            }
            Message::UrlInputChanged(val) => {
                self.url_input = val;
                Task::none()
            }
            Message::SendUrlToPeer(peer_id) => {
                let url = self.url_input.trim().to_string();
                if url.starts_with("http://") || url.starts_with("https://") {
                    self.engine.send(AirBridgeCommand::SendUrls {
                        peer_id,
                        urls: vec![url],
                    });
                    self.url_input.clear();
                    self.page = Page::Transfers;
                } else {
                    self.banner = Some((
                        BannerKind::Warning,
                        "Enter a valid http:// or https:// URL to send.".into(),
                    ));
                }
                Task::none()
            }
            Message::AcceptIncoming(id) => {
                self.pending_requests.retain(|r| r.id != id);
                self.engine.send(AirBridgeCommand::AcceptIncoming(id));
                Task::none()
            }
            Message::DeclineIncoming(id) => {
                self.pending_requests.retain(|r| r.id != id);
                self.engine.send(AirBridgeCommand::DeclineIncoming(id));
                Task::none()
            }
            Message::CancelTransfer(id) => {
                self.pending_requests.retain(|r| r.id != id);
                self.engine.send(AirBridgeCommand::CancelTransfer(id));
                Task::none()
            }
            Message::RetryTransfer(id) => {
                self.engine.send(AirBridgeCommand::RetryTransfer(id));
                Task::none()
            }
            Message::OpenPath(path) => {
                notify::open_in_desktop(&path);
                Task::none()
            }
            Message::OpenDownloadsFolder => {
                let _ = std::fs::create_dir_all(&self.config.download_dir);
                notify::open_in_desktop(&self.config.download_dir);
                Task::none()
            }
            Message::ClearHistory => {
                self.active_transfers.retain(|_, t| {
                    matches!(
                        t.state,
                        TransferState::Active | TransferState::PendingConfirmation
                    )
                });
                self.engine.send(AirBridgeCommand::ClearHistory);
                Task::none()
            }
            Message::RefreshDiagnostics => {
                self.engine.send(AirBridgeCommand::RefreshDiagnostics);
                Task::none()
            }
            Message::RecoverNetwork => {
                self.engine.send(AirBridgeCommand::RecoverNetwork {
                    direct_without_pkexec: false,
                });
                Task::none()
            }
            Message::ToggleFallback => {
                if self.fallback_info.is_some() {
                    self.engine.send(AirBridgeCommand::StopFallback);
                } else {
                    self.engine.send(AirBridgeCommand::StartFallback);
                }
                Task::none()
            }
            // Settings updates
            Message::DeviceNameChanged(v) => {
                self.config.device_name = v;
                Task::none()
            }
            Message::SaveDeviceName => {
                if self.config.device_name.trim().is_empty() {
                    self.config.device_name = "AirBridge".into();
                }
                self.persist_config();
                self.banner = Some((
                    BannerKind::Info,
                    format!("Device name saved as \"{}\".", self.config.device_name),
                ));
                Task::none()
            }
            Message::PickDownloadDir => {
                let current = self.config.download_dir.clone();
                Task::perform(
                    async move {
                        rfd::AsyncFileDialog::new()
                            .set_title("Choose AirBridge download folder")
                            .set_directory(current)
                            .pick_folder()
                            .await
                            .map(|h| h.path().to_path_buf())
                    },
                    Message::DownloadDirPicked,
                )
            }
            Message::DownloadDirPicked(Some(dir)) => {
                self.config.download_dir = dir;
                self.persist_config();
                Task::none()
            }
            Message::DownloadDirPicked(None) => Task::none(),
            Message::ResetDownloadDir => {
                self.config.download_dir = default_download_dir();
                self.persist_config();
                Task::none()
            }
            Message::ToggleStartup(v) => {
                self.config.launch_at_startup = v;
                self.persist_config();
                Task::none()
            }
            Message::ToggleStartMinimized(v) => {
                self.config.start_minimized = v;
                self.persist_config();
                Task::none()
            }
            Message::ToggleMinimizeToTray(v) => {
                self.config.minimize_to_tray = v;
                self.persist_config();
                Task::none()
            }
            Message::ToggleNotifications(v) => {
                self.config.desktop_notifications = v;
                self.persist_config();
                Task::none()
            }
            Message::ToggleSoundEffects(v) => {
                self.config.sound_effects = v;
                self.persist_config();
                Task::none()
            }
            Message::SetTheme(mode) => {
                self.config.theme = mode;
                self.persist_config();
                Task::none()
            }
            Message::SelectBluetoothAdapter(sel) => {
                self.config.bluetooth_adapter = if sel == "Automatic" { None } else { Some(sel) };
                self.persist_config();
                Task::none()
            }
            Message::SelectWifiAdapter(sel) => {
                self.config.wifi_interface = if sel == "Automatic" { None } else { Some(sel) };
                self.persist_config();
                Task::none()
            }
            Message::SelectRadioMode(sel) => {
                self.config.radio_mode = match sel.as_str() {
                    "Shared Only (Never pause Wi-Fi)" => RadioModePreference::SharedOnly,
                    "Borrow Mode (Pause Wi-Fi during session)" => RadioModePreference::Borrow,
                    _ => RadioModePreference::Auto,
                };
                self.persist_config();
                Task::none()
            }
            Message::ToggleAllowBorrow(v) => {
                self.config.allow_borrow_wifi_disconnect = v;
                self.persist_config();
                Task::none()
            }
            Message::ToggleRequireConfirmation(v) => {
                self.config.require_confirmation = v;
                self.persist_config();
                Task::none()
            }
            Message::TogglePreserveMedia(v) => {
                self.config.preserve_original_media = v;
                self.persist_config();
                Task::none()
            }
            Message::ToggleAllowUntested(v) => {
                self.config.allow_untested_hardware = v;
                self.persist_config();
                Task::none()
            }
            Message::ToggleBleListener(v) => {
                self.config.ble_background_listener = v;
                self.persist_config();
                if v {
                    self.engine.send(AirBridgeCommand::StartBleListener);
                } else {
                    self.engine.send(AirBridgeCommand::StopBleListener);
                }
                Task::none()
            }
            Message::MaxSizeChanged(v) => {
                self.max_size_input = v.clone();
                if let Ok(gb) = v.trim().parse::<u64>()
                    && (1..=64).contains(&gb)
                {
                    self.config.max_transfer_size_gib = gb;
                    self.persist_config();
                }
                Task::none()
            }
            // Engine events
            Message::EngineEvent(ev) => self.handle_engine_event(*ev),
            // Tray menu actions
            Message::TrayAction(act) => match act {
                TrayAction::ToggleEnabled => self.update(Message::ToggleReceiving),
                TrayAction::EnableFor10Minutes => self.update(Message::EnableFor10Minutes),
                TrayAction::SendFiles => {
                    self.page = Page::Home;
                    let open = self.open_main_window();
                    let pick = self.update(Message::PickFilesToSend);
                    Task::batch([open, pick])
                }
                TrayAction::OpenDownloadsFolder => {
                    let _ = std::fs::create_dir_all(&self.config.download_dir);
                    notify::open_in_desktop(&self.config.download_dir);
                    Task::none()
                }
                TrayAction::OpenApplication => {
                    self.page = Page::Home;
                    self.open_main_window()
                }
                TrayAction::OpenSettings => {
                    self.page = Page::Settings;
                    self.open_main_window()
                }
                TrayAction::Quit => {
                    self.engine.send(AirBridgeCommand::StopSession);
                    self.engine.send(AirBridgeCommand::StopFallback);
                    iced::exit()
                }
            },
            // Single-instance IPC (from KDE Dolphin "Send with AirBridge" or re-launch)
            Message::IpcRequest(req) => match req {
                IpcRequest::Focus => self.open_main_window(),
                IpcRequest::OpenSettings => {
                    self.page = Page::Settings;
                    self.open_main_window()
                }
                IpcRequest::SendFiles { paths } => {
                    for p in paths {
                        if !self.staged_files.contains(&p) {
                            self.staged_files.push(p);
                        }
                    }
                    self.page = Page::Home;
                    self.pending_borrow_action = Some(PendingBorrowAction::Discover);
                    self.engine.send(AirBridgeCommand::StartDiscovery {
                        force_borrow: false,
                        direct_without_pkexec: false,
                    });
                    self.open_main_window()
                }
            },
            Message::AnimationTick => {
                self.radar_phase = (self.radar_phase + 0.04) % 1.0;
                Task::none()
            }
            Message::DismissBanner => {
                self.banner = None;
                Task::none()
            }
        }
    }

    fn persist_config(&self) {
        self.engine.send(AirBridgeCommand::UpdateConfig(Box::new(
            self.config.clone(),
        )));
        self.sync_tray();
    }

    fn handle_engine_event(&mut self, ev: AirBridgeEvent) -> Task<Message> {
        match ev {
            AirBridgeEvent::Status(s) => {
                if matches!(s, AirBridgeStatus::Off) {
                    self.peers.clear();
                    self.pending_requests.clear();
                }
                self.status = s;
                self.sync_tray();
                Task::none()
            }
            AirBridgeEvent::Notice(m) => {
                self.banner = Some((BannerKind::Info, m));
                Task::none()
            }
            AirBridgeEvent::Warning(m) => {
                self.banner = Some((BannerKind::Warning, m));
                Task::none()
            }
            AirBridgeEvent::Error(m) => {
                self.banner = Some((BannerKind::Error, m));
                Task::none()
            }
            AirBridgeEvent::BorrowPermissionRequired { reason, .. } => {
                self.borrow_prompt = Some(reason);
                Task::none()
            }
            AirBridgeEvent::PeerDiscovered(peer) => {
                self.peers.insert(peer.id.clone(), peer);
                Task::none()
            }
            AirBridgeEvent::PeerLost(id) => {
                self.peers.remove(&id);
                Task::none()
            }
            AirBridgeEvent::IncomingRequest(req) => {
                self.pending_requests.push(req);
                self.page = Page::Home;
                self.open_main_window()
            }
            AirBridgeEvent::TransferUpdated(info) => {
                if !matches!(info.state, TransferState::PendingConfirmation) {
                    self.pending_requests.retain(|r| r.id != info.id);
                }
                self.active_transfers.insert(info.id, info);
                Task::none()
            }
            AirBridgeEvent::HistoryUpdated(entries) => {
                self.history = entries;
                Task::none()
            }
            AirBridgeEvent::DiagnosticsUpdated(diag) => {
                self.diagnostics = Some(*diag);
                Task::none()
            }
            AirBridgeEvent::FallbackStarted(info) => {
                self.fallback_info = Some(info);
                Task::none()
            }
            AirBridgeEvent::FallbackStopped => {
                self.fallback_info = None;
                Task::none()
            }
            AirBridgeEvent::BleWakeDetected => {
                self.banner = Some((
                    BannerKind::Info,
                    "Nearby Apple device opened AirDrop. Enable Receiving to accept files.".into(),
                ));
                Task::none()
            }
        }
    }

    pub fn view(&self, _window: window::Id) -> Element<'_, Message> {
        let p = Palette::for_mode(self.config.theme);

        let sidebar = self.view_sidebar(p);
        let content: Element<'_, Message> = match self.page {
            Page::Home => self.view_home(p),
            Page::Transfers => self.view_transfers(p),
            Page::Diagnostics => self.view_diagnostics(p),
            Page::Fallback => self.view_fallback(p),
            Page::Settings => self.view_settings(p),
        };

        let mut main_col = column![].spacing(14);
        if let Some((kind, msg)) = &self.banner {
            let (bg, border_c, fg) = match kind {
                BannerKind::Info => (p.accent_soft, Color { a: 0.4, ..p.accent }, p.text_primary),
                BannerKind::Warning => (
                    p.warning_soft,
                    Color {
                        a: 0.45,
                        ..p.warning
                    },
                    p.text_primary,
                ),
                BannerKind::Error => (
                    p.danger_soft,
                    Color {
                        a: 0.45,
                        ..p.danger
                    },
                    p.text_primary,
                ),
            };
            let banner = container(
                row![
                    text(msg).size(13).width(Length::Fill),
                    button(text("Dismiss").size(12))
                        .padding([4, 10])
                        .style(theme::glass_button(p))
                        .on_press(Message::DismissBanner),
                ]
                .spacing(12)
                .align_y(Alignment::Center),
            )
            .padding([10, 14])
            .width(Length::Fill)
            .style(theme::tinted_banner(bg, border_c, fg));
            main_col = main_col.push(banner);
        }

        if let Some(reason) = &self.borrow_prompt {
            let borrow_banner = container(
                column![
                    text("Wi-Fi Pause Permission Required (Borrow Mode)")
                        .size(14)
                        .color(p.warning),
                    text(reason).size(13).color(p.text_secondary),
                    row![
                        button(text("Allow Temporary Wi-Fi Pause").size(13))
                            .padding([8, 14])
                            .style(theme::primary_button(p))
                            .on_press(Message::ApproveBorrowAndStart),
                        button(text("Cancel").size(13))
                            .padding([8, 14])
                            .style(theme::glass_button(p))
                            .on_press(Message::DismissBorrowPrompt),
                    ]
                    .spacing(10),
                ]
                .spacing(8),
            )
            .padding(16)
            .width(Length::Fill)
            .style(theme::tinted_banner(
                p.warning_soft,
                Color {
                    a: 0.5,
                    ..p.warning
                },
                p.text_primary,
            ));
            main_col = main_col.push(borrow_banner);
        }

        main_col = main_col.push(scrollable(content).height(Length::Fill).width(Length::Fill));

        let body = row![
            sidebar,
            container(main_col)
                .padding([22, 26])
                .width(Length::Fill)
                .height(Length::Fill),
        ]
        .width(Length::Fill)
        .height(Length::Fill);

        container(body)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(theme::window_shell(p))
            .into()
    }

    fn view_sidebar(&self, p: Palette) -> Element<'_, Message> {
        let header = row![
            icons::logo(34.0),
            column![
                text("AirBridge").size(17).color(p.text_primary),
                text("Native AirDrop").size(11).color(p.text_muted),
            ]
            .spacing(1),
        ]
        .spacing(10)
        .align_y(Alignment::Center);

        let active_count = self
            .active_transfers
            .values()
            .filter(|t| {
                matches!(
                    t.state,
                    TransferState::Active | TransferState::PendingConfirmation
                )
            })
            .count();

        let nav_item = |target: Page, label: &'static str, icon: Element<'static, Message>| {
            let active = self.page == target;
            button(
                row![icon, text(label).size(14)]
                    .spacing(10)
                    .align_y(Alignment::Center),
            )
            .width(Length::Fill)
            .padding([10, 12])
            .style(theme::nav_button(p, active))
            .on_press(Message::Navigate(target))
        };

        let color_for = |target: Page| {
            if self.page == target {
                p.accent
            } else {
                p.text_secondary
            }
        };

        let transfers_label = if active_count > 0 {
            format!("Transfers ({active_count})")
        } else {
            "Transfers".into()
        };

        let transfers_btn = {
            let active = self.page == Page::Transfers;
            button(
                row![
                    icons::transfers(17.0, color_for(Page::Transfers)),
                    text(transfers_label).size(14),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
            )
            .width(Length::Fill)
            .padding([10, 12])
            .style(theme::nav_button(p, active))
            .on_press(Message::Navigate(Page::Transfers))
        };

        let (dot_color, status_text) = self.status_indicator(p);
        let status_footer = container(
            column![
                row![
                    container(Space::new().width(8).height(8))
                        .style(theme::pill_badge(dot_color, dot_color)),
                    text(status_text).size(12).color(p.text_secondary),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
                text(&self.config.device_name).size(12).color(p.text_muted),
            ]
            .spacing(4),
        )
        .padding([10, 12])
        .width(Length::Fill)
        .style(theme::glass_card_elevated(p));

        let nav_col = column![
            header,
            Space::new().height(16),
            nav_item(
                Page::Home,
                "Home",
                icons::home(17.0, color_for(Page::Home)).into()
            ),
            transfers_btn,
            nav_item(
                Page::Diagnostics,
                "Diagnostics",
                icons::diagnostics(17.0, color_for(Page::Diagnostics)).into()
            ),
            nav_item(
                Page::Fallback,
                "Wi-Fi Fallback",
                icons::qr(17.0, color_for(Page::Fallback)).into()
            ),
            nav_item(
                Page::Settings,
                "Settings",
                icons::settings(17.0, color_for(Page::Settings)).into()
            ),
            Space::new().height(Length::Fill),
            status_footer,
        ]
        .spacing(6)
        .width(Length::Fixed(218.0))
        .height(Length::Fill);

        container(nav_col)
            .padding([20, 14])
            .height(Length::Fill)
            .style(theme::sidebar(p))
            .into()
    }

    fn status_indicator(&self, p: Palette) -> (Color, String) {
        match &self.status {
            AirBridgeStatus::Off => (p.text_muted, "AirDrop Off".into()),
            AirBridgeStatus::Starting => (p.warning, "Starting AWDL...".into()),
            AirBridgeStatus::Stopping => (p.warning, "Restoring radio...".into()),
            AirBridgeStatus::ListeningBle => (p.accent, "BLE Listening".into()),
            AirBridgeStatus::Error(_) => (p.danger, "Attention Needed".into()),
            AirBridgeStatus::Active {
                timer_remaining_secs,
                receiving,
                discovering,
                ..
            } => {
                let base = match (*receiving, *discovering) {
                    (true, true) => "Receiving & Scanning",
                    (true, false) => "Visible to iPhone",
                    (false, true) => "Scanning Nearby",
                    (false, false) => "AWDL Ready",
                };
                if let Some(secs) = timer_remaining_secs {
                    (
                        p.success,
                        format!("{base} ({}:{:02})", secs / 60, secs % 60),
                    )
                } else {
                    (p.success, base.into())
                }
            }
        }
    }

    fn view_home(&self, p: Palette) -> Element<'_, Message> {
        let active = matches!(self.status, AirBridgeStatus::Active { .. });
        let (_, status_label) = self.status_indicator(p);

        let mode_badge = match &self.status {
            AirBridgeStatus::Active {
                mode, wifi_paused, ..
            } => {
                let (bg, fg) = if *wifi_paused {
                    (p.warning_soft, p.warning)
                } else {
                    (p.success_soft, p.success)
                };
                container(text(mode).size(12).color(fg))
                    .padding([4, 10])
                    .style(theme::pill_badge(bg, fg))
            }
            _ => {
                let mode_str = self
                    .diagnostics
                    .as_ref()
                    .map(|d| d.operating_mode.label())
                    .unwrap_or("Inspecting hardware...");
                container(text(mode_str).size(12).color(p.text_secondary))
                    .padding([4, 10])
                    .style(theme::pill_badge(p.surface_elevated, p.text_secondary))
            }
        };

        let radar = Canvas::new(RadarOrb {
            active,
            phase: self.radar_phase,
            accent: p.accent,
            is_dark: p.is_dark,
        })
        .width(Length::Fixed(132.0))
        .height(Length::Fixed(132.0));

        let primary_toggle_label = if self.is_active() {
            "Disable AirDrop"
        } else {
            "Enable Receiving"
        };

        let is_active = self.is_active();
        let hero_actions = row![
            button(text(primary_toggle_label).size(14))
                .padding([10, 18])
                .style(move |t, s| {
                    if is_active {
                        theme::danger_button(p)(t, s)
                    } else {
                        theme::primary_button(p)(t, s)
                    }
                })
                .on_press(Message::ToggleReceiving),
            button(text("Receive 10 min").size(13))
                .padding([10, 14])
                .style(theme::glass_button(p))
                .on_press(Message::EnableFor10Minutes),
            button(
                row![
                    icons::send(14.0, p.text_primary),
                    text("Send Files").size(13),
                ]
                .spacing(7)
                .align_y(Alignment::Center),
            )
            .padding([10, 14])
            .style(theme::glass_button(p))
            .on_press(Message::PickFilesToSend),
            button(
                text(
                    if matches!(
                        self.status,
                        AirBridgeStatus::Active {
                            discovering: true,
                            ..
                        }
                    ) {
                        "Stop Scan"
                    } else {
                        "Find Devices"
                    }
                )
                .size(13)
            )
            .padding([10, 14])
            .style(theme::glass_button(p))
            .on_press(Message::ToggleDiscovery),
        ]
        .spacing(10)
        .align_y(Alignment::Center);

        let hero_card = container(
            row![
                radar,
                column![
                    row![
                        text(&self.config.device_name).size(24).color(p.text_primary),
                        mode_badge,
                    ]
                    .spacing(12)
                    .align_y(Alignment::Center),
                    text(status_label).size(14).color(if active {
                        p.success
                    } else {
                        p.text_secondary
                    }),
                    text("Open Share → AirDrop on your iPhone (Everyone for 10 Minutes) to send directly to this laptop, or drag & drop files here to send.")
                        .size(12)
                        .color(p.text_muted),
                    Space::new().height(6),
                    hero_actions,
                ]
                .spacing(6)
                .width(Length::Fill),
            ]
            .spacing(22)
            .align_y(Alignment::Center),
        )
        .padding(22)
        .width(Length::Fill)
        .style(theme::glass_panel(p));

        let mut page = column![hero_card].spacing(18);

        // Incoming confirmation requests (top priority!)
        for req in &self.pending_requests {
            let summary = if req.file_count <= 1 {
                format!(
                    "{} • {} • {}",
                    req.summary_name,
                    req.file_type,
                    format_bytes(req.total_bytes)
                )
            } else {
                format!(
                    "{} + {} more • {} files • {}",
                    req.summary_name,
                    req.file_count - 1,
                    req.file_count,
                    format_bytes(req.total_bytes)
                )
            };
            let card = container(
                row![
                    icons::phone(28.0, p.accent),
                    column![
                        text(format!("Incoming AirDrop from {}", req.sender_name))
                            .size(15)
                            .color(p.text_primary),
                        text(summary).size(13).color(p.text_secondary),
                    ]
                    .spacing(3)
                    .width(Length::Fill),
                    button(text("Decline").size(13))
                        .padding([9, 16])
                        .style(theme::danger_button(p))
                        .on_press(Message::DeclineIncoming(req.id)),
                    button(text("Accept").size(13))
                        .padding([9, 18])
                        .style(theme::success_button(p))
                        .on_press(Message::AcceptIncoming(req.id)),
                ]
                .spacing(12)
                .align_y(Alignment::Center),
            )
            .padding(18)
            .width(Length::Fill)
            .style(theme::tinted_banner(
                p.accent_soft,
                Color {
                    a: 0.55,
                    ..p.accent
                },
                p.text_primary,
            ));
            page = page.push(card);
        }

        // Staged files bar (from File Picker, Drag & Drop, or Dolphin "Send with AirBridge")
        if !self.staged_files.is_empty() {
            let names: Vec<String> = self
                .staged_files
                .iter()
                .take(4)
                .filter_map(|f| f.file_name().map(|n| n.to_string_lossy().to_string()))
                .collect();
            let extra = self.staged_files.len().saturating_sub(4);
            let label = if extra > 0 {
                format!("{} (+{} more)", names.join(", "), extra)
            } else {
                names.join(", ")
            };
            let staged_bar = container(
                row![
                    column![
                        text(format!(
                            "Ready to send ({} file(s))",
                            self.staged_files.len()
                        ))
                        .size(14)
                        .color(p.text_primary),
                        text(label).size(12).color(p.text_secondary),
                    ]
                    .spacing(3)
                    .width(Length::Fill),
                    button(text("Add More").size(12))
                        .padding([7, 12])
                        .style(theme::glass_button(p))
                        .on_press(Message::PickFilesToSend),
                    button(text("Clear").size(12))
                        .padding([7, 12])
                        .style(theme::danger_button(p))
                        .on_press(Message::ClearStagedFiles),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
            )
            .padding(14)
            .width(Length::Fill)
            .style(theme::glass_card_elevated(p));
            page = page.push(staged_bar);
        }

        // Nearby Apple devices section
        let mut peers_col = column![
            row![
                text("Nearby Apple Devices").size(16).color(p.text_primary),
                Space::new().width(Length::Fill),
                text(format!("{} found", self.peers.len()))
                    .size(12)
                    .color(p.text_muted),
            ]
            .align_y(Alignment::Center),
        ]
        .spacing(10);

        if self.peers.is_empty() {
            peers_col = peers_col.push(
                container(
                    text("No nearby Apple devices discovered yet. Unlock your iPhone with AirDrop set to Everyone for 10 Minutes, then click Find Devices or drop files here.")
                        .size(13)
                        .color(p.text_muted),
                )
                .padding(16)
                .width(Length::Fill)
                .style(theme::glass_card_elevated(p)),
            );
        } else {
            for peer in self.peers.values() {
                let mut actions = row![].spacing(8);
                if !self.staged_files.is_empty() {
                    actions = actions.push(
                        button(text(format!("Send {} File(s)", self.staged_files.len())).size(12))
                            .padding([7, 14])
                            .style(theme::primary_button(p))
                            .on_press(Message::SendStagedToPeer(peer.id.clone())),
                    );
                } else {
                    actions = actions.push(
                        button(text("Choose Files...").size(12))
                            .padding([7, 12])
                            .style(theme::glass_button(p))
                            .on_press(Message::PickFilesToSend),
                    );
                }
                if !self.url_input.trim().is_empty() {
                    actions = actions.push(
                        button(text("Send URL").size(12))
                            .padding([7, 12])
                            .style(theme::primary_button(p))
                            .on_press(Message::SendUrlToPeer(peer.id.clone())),
                    );
                }
                let card = container(
                    row![
                        icons::phone(22.0, p.accent),
                        column![
                            text(&peer.name).size(14).color(p.text_primary),
                            text(&peer.model).size(12).color(p.text_muted),
                        ]
                        .spacing(2)
                        .width(Length::Fill),
                        actions,
                    ]
                    .spacing(12)
                    .align_y(Alignment::Center),
                )
                .padding(14)
                .width(Length::Fill)
                .style(theme::glass_card_elevated(p));
                peers_col = peers_col.push(card);
            }
            // Optional quick URL share input when peers are nearby
            peers_col = peers_col.push(
                row![
                    text_input(
                        "Share a web link (https://...) to a discovered iPhone",
                        &self.url_input
                    )
                    .on_input(Message::UrlInputChanged)
                    .padding(9)
                    .size(13)
                    .style(theme::glass_input(p))
                    .width(Length::Fill),
                ]
                .spacing(8),
            );
        }
        page = page.push(
            container(peers_col)
                .padding(18)
                .width(Length::Fill)
                .style(theme::glass_panel(p)),
        );

        // Recent transfers summary
        let mut recent_col = column![
            row![
                text("Recent Transfers").size(16).color(p.text_primary),
                Space::new().width(Length::Fill),
                button(
                    row![
                        icons::folder(14.0, p.text_secondary),
                        text("Open Downloads").size(12),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                )
                .padding([6, 10])
                .style(theme::glass_button(p))
                .on_press(Message::OpenDownloadsFolder),
                button(text("View All").size(12))
                    .padding([6, 10])
                    .style(theme::glass_button(p))
                    .on_press(Message::Navigate(Page::Transfers)),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        ]
        .spacing(10);

        if self.history.is_empty() {
            recent_col = recent_col.push(
                text(
                    "No transfers recorded yet. Received files are saved to ~/Downloads/AirBridge.",
                )
                .size(13)
                .color(p.text_muted),
            );
        } else {
            for entry in self.history.iter().take(4) {
                recent_col = recent_col.push(self.view_history_row(p, entry));
            }
        }
        page = page.push(
            container(recent_col)
                .padding(18)
                .width(Length::Fill)
                .style(theme::glass_panel(p)),
        );

        page.into()
    }

    fn view_transfers(&self, p: Palette) -> Element<'_, Message> {
        let header = row![
            column![
                text("Transfers").size(22).color(p.text_primary),
                text(format!(
                    "Destination: {}",
                    self.config.download_dir.display()
                ))
                .size(12)
                .color(p.text_muted),
            ]
            .spacing(3)
            .width(Length::Fill),
            button(text("Open Folder").size(13))
                .padding([8, 14])
                .style(theme::glass_button(p))
                .on_press(Message::OpenDownloadsFolder),
            button(text("Clear History").size(13))
                .padding([8, 14])
                .style(theme::danger_button(p))
                .on_press(Message::ClearHistory),
        ]
        .spacing(10)
        .align_y(Alignment::Center);

        let mut col = column![header].spacing(16);

        // Active & in-session transfers
        let live: Vec<&TransferProgressInfo> = self
            .active_transfers
            .values()
            .filter(|t| {
                matches!(
                    t.state,
                    TransferState::Active
                        | TransferState::PendingConfirmation
                        | TransferState::Failed(_)
                )
            })
            .collect();

        if !live.is_empty() {
            let mut active_box = column![
                text("Active & Recent Session")
                    .size(15)
                    .color(p.text_primary)
            ]
            .spacing(10);
            for t in live {
                active_box = active_box.push(self.view_active_transfer_card(p, t));
            }
            col = col.push(
                container(active_box)
                    .padding(18)
                    .width(Length::Fill)
                    .style(theme::glass_panel(p)),
            );
        }

        // Completed / History transfers
        let mut hist_box =
            column![text("Transfer History").size(15).color(p.text_primary)].spacing(10);
        if self.history.is_empty() {
            hist_box = hist_box.push(
                text("No completed or past transfers yet.")
                    .size(13)
                    .color(p.text_muted),
            );
        } else {
            for entry in &self.history {
                hist_box = hist_box.push(self.view_history_row(p, entry));
            }
        }
        col = col.push(
            container(hist_box)
                .padding(18)
                .width(Length::Fill)
                .style(theme::glass_panel(p)),
        );

        col.into()
    }

    fn view_active_transfer_card<'a>(
        &self,
        p: Palette,
        t: &'a TransferProgressInfo,
    ) -> Element<'a, Message> {
        let dir_label = match t.direction {
            TransferDirection::Incoming => "Receiving from",
            TransferDirection::Outgoing => "Sending to",
        };
        let ratio = if t.total_bytes > 0 {
            (t.transferred_bytes as f32 / t.total_bytes as f32).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let eta_text = match t.eta_seconds {
            Some(0) => "finishing".into(),
            Some(s) if s >= 60 => format!("{}m {}s remaining", s / 60, s % 60),
            Some(s) => format!("{s}s remaining"),
            None => "calculating...".into(),
        };

        let mut action_row = row![].spacing(8);
        match &t.state {
            TransferState::Active | TransferState::PendingConfirmation => {
                action_row = action_row.push(
                    button(text("Cancel").size(12))
                        .padding([6, 12])
                        .style(theme::danger_button(p))
                        .on_press(Message::CancelTransfer(t.id)),
                );
            }
            TransferState::Failed(_) if t.direction == TransferDirection::Outgoing => {
                action_row = action_row.push(
                    button(text("Retry").size(12))
                        .padding([6, 12])
                        .style(theme::primary_button(p))
                        .on_press(Message::RetryTransfer(t.id)),
                );
            }
            _ => {}
        }

        let subtitle = match &t.state {
            TransferState::PendingConfirmation => {
                format!("{dir_label} {} • Waiting for confirmation...", t.peer_name)
            }
            TransferState::Active => format!(
                "{dir_label} {} • {} / {} • {}/s • {}",
                t.peer_name,
                format_bytes(t.transferred_bytes),
                format_bytes(t.total_bytes),
                format_bytes(t.speed_bps),
                eta_text,
            ),
            TransferState::Failed(err) => format!("{dir_label} {} • Failed: {err}", t.peer_name),
            _ => format!("{dir_label} {}", t.peer_name),
        };

        container(
            column![
                row![
                    column![
                        text(format!("{} ({})", t.summary_name, t.file_type))
                            .size(14)
                            .color(p.text_primary),
                        text(subtitle).size(12).color(p.text_secondary),
                    ]
                    .spacing(2)
                    .width(Length::Fill),
                    action_row,
                ]
                .align_y(Alignment::Center),
                progress_bar(0.0..=1.0, ratio)
                    .girth(6.0)
                    .style(theme::glass_progress(p)),
            ]
            .spacing(8),
        )
        .padding(14)
        .width(Length::Fill)
        .style(theme::glass_card_elevated(p))
        .into()
    }

    fn view_history_row<'a>(&self, p: Palette, entry: &'a HistoryEntry) -> Element<'a, Message> {
        let dir_arrow = match entry.direction {
            HistoryDirection::Incoming => "Received",
            HistoryDirection::Outgoing => "Sent",
        };
        let (badge_bg, badge_fg, badge_text) = match entry.status {
            HistoryStatus::Completed => (p.success_soft, p.success, "Completed"),
            HistoryStatus::Failed => (p.danger_soft, p.danger, "Failed"),
            HistoryStatus::Declined => (p.warning_soft, p.warning, "Declined"),
            HistoryStatus::Cancelled => (p.surface, p.text_muted, "Cancelled"),
        };

        let meta = format!(
            "{dir_arrow} • {} • {} • {}/s • {}",
            entry.peer_name,
            format_bytes(entry.total_bytes),
            format_bytes(entry.avg_speed_bps),
            entry.transport
        );

        let mut actions = row![
            container(text(badge_text).size(11).color(badge_fg))
                .padding([3, 9])
                .style(theme::pill_badge(badge_bg, badge_fg)),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        if entry.status == HistoryStatus::Completed
            && let Some(first) = entry.saved_paths.first()
            && first.exists()
        {
            actions = actions.push(
                button(text("Open File").size(12))
                    .padding([5, 10])
                    .style(theme::glass_button(p))
                    .on_press(Message::OpenPath(first.clone())),
            );
        }

        container(
            row![
                column![
                    text(if entry.file_count > 1 {
                        format!("{} (+{} more)", entry.summary_name, entry.file_count - 1)
                    } else {
                        entry.summary_name.clone()
                    })
                    .size(14)
                    .color(p.text_primary),
                    text(meta).size(12).color(p.text_muted),
                ]
                .spacing(2)
                .width(Length::Fill),
                actions,
            ]
            .spacing(12)
            .align_y(Alignment::Center),
        )
        .padding([11, 14])
        .width(Length::Fill)
        .style(theme::glass_card_elevated(p))
        .into()
    }

    fn view_diagnostics(&self, p: Palette) -> Element<'_, Message> {
        let header = row![
            column![
                text("Hardware & Network Diagnostics").size(22).color(p.text_primary),
                text("Live inspection of Wi-Fi chipset, driver, Bluetooth LE, AWDL, kernel TUN, and firewall.")
                    .size(12)
                    .color(p.text_muted),
            ]
            .spacing(3)
            .width(Length::Fill),
            button(text("Recover Wi-Fi").size(13))
                .padding([8, 14])
                .style(theme::glass_button(p))
                .on_press(Message::RecoverNetwork),
            button(text("Refresh").size(13))
                .padding([8, 14])
                .style(theme::primary_button(p))
                .on_press(Message::RefreshDiagnostics),
        ]
        .spacing(10)
        .align_y(Alignment::Center);

        let mut col = column![header].spacing(16);

        let Some(d) = &self.diagnostics else {
            col = col.push(
                text("Collecting diagnostics...")
                    .size(14)
                    .color(p.text_secondary),
            );
            return col.into();
        };

        let (compat_bg, compat_fg) = match d.compatibility {
            CompatibilityState::FullyCompatible => (p.success_soft, p.success),
            CompatibilityState::PartiallyCompatible => (p.accent_soft, p.accent),
            CompatibilityState::AdditionalConfigurationRequired | CompatibilityState::Untested => {
                (p.warning_soft, p.warning)
            }
            CompatibilityState::UnsupportedHardware => (p.danger_soft, p.danger),
        };

        let summary = container(
            column![
                row![
                    text("Compatibility Status").size(15).color(p.text_primary),
                    Space::new().width(Length::Fill),
                    container(text(d.compatibility.label()).size(13).color(compat_fg))
                        .padding([5, 12])
                        .style(theme::pill_badge(compat_bg, compat_fg)),
                ]
                .align_y(Alignment::Center),
                rule::horizontal(1).style(theme::subtle_rule(p)),
                diag_kv(p, "Operating Mode", d.operating_mode.label()),
                diag_kv(
                    p,
                    "AWDL Availability",
                    if d.awdl_available {
                        "Supported by Wi-Fi driver"
                    } else {
                        "Unavailable"
                    }
                ),
                diag_kv(
                    p,
                    "Real Transfer Verified",
                    if d.real_transfer_verified {
                        "Verified on this hardware"
                    } else {
                        "Not yet verified with an iPhone (required for Fully Compatible)"
                    }
                ),
                diag_kv(p, "Kernel Version", &d.kernel_version),
                diag_kv(
                    p,
                    "Regulatory Domain",
                    d.regulatory_domain.as_deref().unwrap_or("Unknown")
                ),
                diag_kv(
                    p,
                    "UFW Firewall",
                    if !d.ufw_enabled {
                        "Disabled"
                    } else if d.ufw_awdl_allowed == Some(true) {
                        "Enabled (awdl0 rules configured)"
                    } else {
                        "Enabled (allow awdl0 UDP 5353 & TCP 8770:8771)"
                    }
                ),
            ]
            .spacing(9),
        )
        .padding(18)
        .width(Length::Fill)
        .style(theme::glass_panel(p));
        col = col.push(summary);

        // Wi-Fi adapters
        let mut wifi_box =
            column![text("Wi-Fi Adapters").size(15).color(p.text_primary)].spacing(10);
        for w in &d.wifi_adapters {
            let line1 = format!(
                "{} ({}) — driver: {} [{}]{}",
                w.interface,
                w.phy,
                w.driver,
                w.device_id.as_deref().unwrap_or("unknown"),
                if w.is_usb { " • USB" } else { " • PCIe" }
            );
            let line2 = format!(
                "SSID: {} • Channel: {:?} • Monitor: {} • P2P-GO: {} • TX social ch: {:?} • Quirk: {}/{}",
                w.connected_ssid.as_deref().unwrap_or("Disconnected"),
                w.current_channel,
                w.supports_monitor,
                w.supports_p2p_go,
                w.tx_social_channels,
                w.quirk_status,
                w.quirk_mode,
            );
            wifi_box = wifi_box.push(
                container(
                    column![
                        text(line1).size(13).color(p.text_primary),
                        text(line2).size(12).color(p.text_secondary),
                    ]
                    .spacing(3),
                )
                .padding(12)
                .width(Length::Fill)
                .style(theme::glass_card_elevated(p)),
            );
        }
        col = col.push(
            container(wifi_box)
                .padding(18)
                .width(Length::Fill)
                .style(theme::glass_panel(p)),
        );

        // Bluetooth + Dependencies
        let mut deps_box = column![
            text("Bluetooth & Dependencies")
                .size(15)
                .color(p.text_primary)
        ]
        .spacing(8);
        for bt in &d.bluetooth_adapters {
            let details = format!(
                "Powered: {} • BLE Advertising: {} ({} instances) • {}",
                bt.powered,
                bt.ble_advertising_supported,
                bt.max_adv_instances,
                bt.address.as_deref().unwrap_or("unknown")
            );
            deps_box = deps_box.push(diag_dep_row(
                p,
                format!("Bluetooth ({})", bt.adapter_id),
                bt.powered && bt.ble_advertising_supported,
                details,
            ));
        }
        for dep in &d.dependencies {
            deps_box = deps_box.push(diag_dep_row(
                p,
                dep.name.clone(),
                dep.available,
                dep.details.clone(),
            ));
        }
        col = col.push(
            container(deps_box)
                .padding(18)
                .width(Length::Fill)
                .style(theme::glass_panel(p)),
        );

        // Issues & recommendations
        if !d.issues.is_empty() {
            let mut issue_box = column![
                text("Detected Problems & Recommended Solutions")
                    .size(15)
                    .color(p.text_primary)
            ]
            .spacing(10);
            for issue in &d.issues {
                let (bg, fg) = match issue.severity.as_str() {
                    "error" => (p.danger_soft, p.danger),
                    "warning" => (p.warning_soft, p.warning),
                    _ => (p.accent_soft, p.accent),
                };
                issue_box = issue_box.push(
                    container(
                        column![
                            text(&issue.title).size(13).color(fg),
                            text(&issue.recommendation).size(12).color(p.text_secondary),
                        ]
                        .spacing(4),
                    )
                    .padding(12)
                    .width(Length::Fill)
                    .style(theme::tinted_banner(
                        bg,
                        Color { a: 0.4, ..fg },
                        p.text_primary,
                    )),
                );
            }
            col = col.push(
                container(issue_box)
                    .padding(18)
                    .width(Length::Fill)
                    .style(theme::glass_panel(p)),
            );
        }

        col.into()
    }

    fn view_fallback(&self, p: Palette) -> Element<'_, Message> {
        let notice = container(
            column![
                text("Separate Transfer Method — Local Wi-Fi Fallback (Non-AWDL)")
                    .size(14)
                    .color(p.accent),
                text("Native AirDrop (Home tab) is always AirBridge's primary transfer engine. Use this optional fallback only if native AWDL is unavailable on a given network or adapter. No web server runs in the background unless you explicitly start a session here.")
                    .size(12)
                    .color(p.text_secondary),
            ]
            .spacing(6),
        )
        .padding(16)
        .width(Length::Fill)
        .style(theme::tinted_banner(
            p.accent_soft,
            Color { a: 0.45, ..p.accent },
            p.text_primary,
        ));

        let body: Element<'_, Message> = if let Some(info) = &self.fallback_info {
            let qr_canvas = Canvas::new(QrMatrix {
                size: info.qr_size,
                modules: info.qr_modules.clone(),
            })
            .width(Length::Fixed(210.0))
            .height(Length::Fixed(210.0));

            container(
                row![
                    container(qr_canvas)
                        .padding(10)
                        .style(theme::glass_card_elevated(p)),
                    column![
                        text("Scan with iPhone Camera -> Safari").size(18).color(p.text_primary),
                        text("Make sure your iPhone and laptop are on the same local Wi-Fi network. Files arrive directly at original quality in ~/Downloads/AirBridge.")
                            .size(13)
                            .color(p.text_secondary),
                        container(text(&info.url).size(13).color(p.accent))
                            .padding([8, 12])
                            .style(theme::glass_card_elevated(p)),
                        Space::new().height(6),
                        button(text("Stop Fallback Server").size(13))
                            .padding([10, 18])
                            .style(theme::danger_button(p))
                            .on_press(Message::ToggleFallback),
                    ]
                    .spacing(10)
                    .width(Length::Fill),
                ]
                .spacing(22)
                .align_y(Alignment::Center),
            )
            .padding(22)
            .width(Length::Fill)
            .style(theme::glass_panel(p))
            .into()
        } else {
            container(
                column![
                    text("Fallback Server Is Off").size(18).color(p.text_primary),
                    text("Zero ports are open while disabled. Click below to start a temporary one-time-token Safari upload session on your local network.")
                        .size(13)
                        .color(p.text_secondary),
                    Space::new().height(4),
                    button(text("Start Temporary Safari + QR Session").size(13))
                        .padding([10, 18])
                        .style(theme::primary_button(p))
                        .on_press(Message::ToggleFallback),
                ]
                .spacing(10),
            )
            .padding(22)
            .width(Length::Fill)
            .style(theme::glass_panel(p))
            .into()
        };

        column![
            text("Local Wi-Fi Fallback").size(22).color(p.text_primary),
            notice,
            body,
        ]
        .spacing(16)
        .into()
    }

    fn view_settings(&self, p: Palette) -> Element<'_, Message> {
        let mut wifi_opts = vec!["Automatic".to_string()];
        let mut bt_opts = vec!["Automatic".to_string()];
        if let Some(d) = &self.diagnostics {
            for w in &d.wifi_adapters {
                wifi_opts.push(w.interface.clone());
            }
            for b in &d.bluetooth_adapters {
                bt_opts.push(b.adapter_id.clone());
            }
        }
        let selected_wifi = self
            .config
            .wifi_interface
            .clone()
            .unwrap_or_else(|| "Automatic".into());
        let selected_bt = self
            .config
            .bluetooth_adapter
            .clone()
            .unwrap_or_else(|| "Automatic".into());

        let radio_modes = vec![
            "Auto (Prefer Shared)".to_string(),
            "Shared Only (Never pause Wi-Fi)".to_string(),
            "Borrow Mode (Pause Wi-Fi during session)".to_string(),
        ];
        let selected_radio_mode = match self.config.radio_mode {
            RadioModePreference::Auto => "Auto (Prefer Shared)".to_string(),
            RadioModePreference::SharedOnly => "Shared Only (Never pause Wi-Fi)".to_string(),
            RadioModePreference::Borrow => "Borrow Mode (Pause Wi-Fi during session)".to_string(),
        };

        let general = container(
            column![
                text("General & Appearance").size(16).color(p.text_primary),
                rule::horizontal(1).style(theme::subtle_rule(p)),
                row![
                    text("Device Name")
                        .size(13)
                        .color(p.text_secondary)
                        .width(Length::Fixed(180.0)),
                    text_input("Lenovo LOQ", &self.config.device_name)
                        .on_input(Message::DeviceNameChanged)
                        .on_submit(Message::SaveDeviceName)
                        .padding(8)
                        .size(13)
                        .style(theme::glass_input(p))
                        .width(Length::Fill),
                    button(text("Save").size(12))
                        .padding([8, 14])
                        .style(theme::primary_button(p))
                        .on_press(Message::SaveDeviceName),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
                row![
                    text("Download Folder")
                        .size(13)
                        .color(p.text_secondary)
                        .width(Length::Fixed(180.0)),
                    text(self.config.download_dir.display().to_string())
                        .size(13)
                        .color(p.text_primary)
                        .width(Length::Fill),
                    button(text("Browse...").size(12))
                        .padding([7, 12])
                        .style(theme::glass_button(p))
                        .on_press(Message::PickDownloadDir),
                    button(text("Reset").size(12))
                        .padding([7, 10])
                        .style(theme::glass_button(p))
                        .on_press(Message::ResetDownloadDir),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
                row![
                    text("Theme")
                        .size(13)
                        .color(p.text_secondary)
                        .width(Length::Fixed(180.0)),
                    button(text("Dark (Liquid Glass)").size(12))
                        .padding([7, 14])
                        .style({
                            let is_dark_sel = self.config.theme == ThemeMode::Dark;
                            move |t, s| {
                                if is_dark_sel {
                                    theme::primary_button(p)(t, s)
                                } else {
                                    theme::glass_button(p)(t, s)
                                }
                            }
                        })
                        .on_press(Message::SetTheme(ThemeMode::Dark)),
                    button(text("Light").size(12))
                        .padding([7, 14])
                        .style({
                            let is_light_sel = self.config.theme == ThemeMode::Light;
                            move |t, s| {
                                if is_light_sel {
                                    theme::primary_button(p)(t, s)
                                } else {
                                    theme::glass_button(p)(t, s)
                                }
                            }
                        })
                        .on_press(Message::SetTheme(ThemeMode::Light)),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
                setting_toggle(
                    p,
                    "Launch at startup",
                    self.config.launch_at_startup,
                    Message::ToggleStartup
                ),
                setting_toggle(
                    p,
                    "Start minimized to tray",
                    self.config.start_minimized,
                    Message::ToggleStartMinimized
                ),
                setting_toggle(
                    p,
                    "Minimize to KDE system tray on close",
                    self.config.minimize_to_tray,
                    Message::ToggleMinimizeToTray
                ),
                setting_toggle(
                    p,
                    "Desktop notifications (with Accept/Decline)",
                    self.config.desktop_notifications,
                    Message::ToggleNotifications
                ),
                setting_toggle(
                    p,
                    "Sound effects",
                    self.config.sound_effects,
                    Message::ToggleSoundEffects
                ),
            ]
            .spacing(12),
        )
        .padding(18)
        .width(Length::Fill)
        .style(theme::glass_panel(p));

        let network = container(
            column![
                text("Adapters, Security & Advanced Network")
                    .size(16)
                    .color(p.text_primary),
                rule::horizontal(1).style(theme::subtle_rule(p)),
                row![
                    text("Wi-Fi Adapter")
                        .size(13)
                        .color(p.text_secondary)
                        .width(Length::Fixed(180.0)),
                    pick_list(wifi_opts, Some(selected_wifi), Message::SelectWifiAdapter)
                        .width(Length::Fill),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
                row![
                    text("Bluetooth Adapter")
                        .size(13)
                        .color(p.text_secondary)
                        .width(Length::Fixed(180.0)),
                    pick_list(bt_opts, Some(selected_bt), Message::SelectBluetoothAdapter)
                        .width(Length::Fill),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
                row![
                    text("AWDL Radio Mode")
                        .size(13)
                        .color(p.text_secondary)
                        .width(Length::Fixed(180.0)),
                    pick_list(
                        radio_modes,
                        Some(selected_radio_mode),
                        Message::SelectRadioMode
                    )
                    .width(Length::Fill),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
                row![
                    text("Max Transfer Limit (GiB)")
                        .size(13)
                        .color(p.text_secondary)
                        .width(Length::Fixed(180.0)),
                    text_input("16", &self.max_size_input)
                        .on_input(Message::MaxSizeChanged)
                        .padding(7)
                        .size(13)
                        .style(theme::glass_input(p))
                        .width(Length::Fixed(90.0)),
                    text(
                        "Single file ODC CPIO supports up to 8 GiB; multi-file batches up to limit."
                    )
                    .size(12)
                    .color(p.text_muted),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
                setting_toggle(
                    p,
                    "Allow temporary Wi-Fi pause in Borrow mode (auto-restores on exit/crash)",
                    self.config.allow_borrow_wifi_disconnect,
                    Message::ToggleAllowBorrow,
                ),
                setting_toggle(
                    p,
                    "Require explicit confirmation for incoming transfers (recommended)",
                    self.config.require_confirmation,
                    Message::ToggleRequireConfirmation,
                ),
                setting_toggle(
                    p,
                    "Preserve original HEIC/HEIF/HEVC/Live Photo quality",
                    self.config.preserve_original_media,
                    Message::TogglePreserveMedia,
                ),
                setting_toggle(
                    p,
                    "Event-driven BLE background listener (low power, Wi-Fi untouched)",
                    self.config.ble_background_listener,
                    Message::ToggleBleListener,
                ),
                setting_toggle(
                    p,
                    "Allow untested Wi-Fi hardware",
                    self.config.allow_untested_hardware,
                    Message::ToggleAllowUntested,
                ),
                Space::new().height(4),
                row![
                    button(text("Open Hardware Diagnostics").size(13))
                        .padding([8, 14])
                        .style(theme::glass_button(p))
                        .on_press(Message::Navigate(Page::Diagnostics)),
                    button(text("Recover Network Settings").size(13))
                        .padding([8, 14])
                        .style(theme::glass_button(p))
                        .on_press(Message::RecoverNetwork),
                ]
                .spacing(10),
            ]
            .spacing(12),
        )
        .padding(18)
        .width(Length::Fill)
        .style(theme::glass_panel(p));

        column![
            text("Settings").size(22).color(p.text_primary),
            general,
            network,
        ]
        .spacing(16)
        .into()
    }
}

fn setting_toggle<'a>(
    p: Palette,
    label: &'a str,
    checked: bool,
    on_toggle: impl Fn(bool) -> Message + 'a,
) -> Element<'a, Message> {
    row![
        text(label)
            .size(13)
            .color(p.text_primary)
            .width(Length::Fill),
        toggler(checked).on_toggle(on_toggle),
    ]
    .align_y(Alignment::Center)
    .into()
}

fn diag_kv<'a>(p: Palette, key: &'a str, val: &'a str) -> Element<'a, Message> {
    row![
        text(key)
            .size(13)
            .color(p.text_muted)
            .width(Length::Fixed(185.0)),
        text(val)
            .size(13)
            .color(p.text_primary)
            .align_x(Horizontal::Left)
            .align_y(Vertical::Center),
    ]
    .spacing(10)
    .into()
}

fn diag_dep_row<'a>(p: Palette, name: String, ok: bool, details: String) -> Element<'a, Message> {
    let (bg, fg, label) = if ok {
        (p.success_soft, p.success, "OK")
    } else {
        (p.warning_soft, p.warning, "ACTION")
    };
    row![
        container(text(label).size(11).color(fg))
            .padding([2, 8])
            .style(theme::pill_badge(bg, fg)),
        text(name)
            .size(13)
            .color(p.text_primary)
            .width(Length::Fixed(210.0)),
        text(details).size(12).color(p.text_secondary),
    ]
    .spacing(10)
    .align_y(Alignment::Center)
    .into()
}

async fn recv_unbounded<T>(rx: &mut Option<mpsc::UnboundedReceiver<T>>) -> Option<T> {
    match rx.as_mut() {
        Some(r) => r.recv().await,
        None => std::future::pending().await,
    }
}
