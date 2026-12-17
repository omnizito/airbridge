//! Single-instance runtime Unix socket IPC (`$XDG_RUNTIME_DIR/airbridge.sock`)
//! so launching AirBridge again or clicking "Send with AirBridge" in KDE Dolphin
//! seamlessly hands files or focus requests to the running tray/GUI instance.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::mpsc;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum IpcRequest {
    Focus,
    OpenSettings,
    SendFiles { paths: Vec<PathBuf> },
}

pub fn socket_path() -> PathBuf {
    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp"));
    base.join("airbridge.sock")
}

/// Attempts to forward a request to an already-running AirBridge instance.
/// Returns `true` if an existing instance accepted the command.
pub async fn try_send_to_existing(req: &IpcRequest) -> bool {
    let path = socket_path();
    let Ok(mut stream) = UnixStream::connect(&path).await else {
        return false;
    };
    let Ok(json) = serde_json::to_string(req) else {
        return false;
    };
    if stream
        .write_all(format!("{json}\n").as_bytes())
        .await
        .is_err()
    {
        return false;
    }
    let _ = stream.flush().await;
    true
}

/// Starts listening on the single-instance Unix socket and forwards incoming commands.
pub fn spawn_ipc_listener() -> mpsc::UnboundedReceiver<IpcRequest> {
    let (tx, rx) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        let path = socket_path();
        if path.exists() {
            let _ = tokio::fs::remove_file(&path).await;
        }
        let Ok(listener) = UnixListener::bind(&path) else {
            tracing::warn!(
                "could not bind single-instance socket at {}",
                path.display()
            );
            return;
        };
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                break;
            };
            let tx_clone = tx.clone();
            tokio::spawn(async move {
                let mut reader = BufReader::new(stream);
                let mut line = String::new();
                if reader.read_line(&mut line).await.is_ok()
                    && let Ok(req) = serde_json::from_str::<IpcRequest>(line.trim())
                {
                    let _ = tx_clone.send(req);
                }
            });
        }
    });
    rx
}
