//! Native KDE Plasma desktop notifications via `org.freedesktop.Notifications` (D-Bus)
//! with interactive Accept/Decline actions and optional system sound cues.

use futures_util::StreamExt;
use std::collections::HashMap;
use std::path::Path;
use std::process::Stdio;
use tokio::process::Command;
use tokio::sync::mpsc;
use zbus::MatchRule;
use zbus::message::Type as MessageType;
use zbus::zvariant::Value;

const NOTIFY_DEST: &str = "org.freedesktop.Notifications";
const NOTIFY_PATH: &str = "/org/freedesktop/Notifications";
const NOTIFY_IFACE: &str = "org.freedesktop.Notifications";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotificationAction {
    Accept(u64),
    Decline(u64),
    OpenFolder,
}

/// Sends a standard informational or completion KDE notification.
pub async fn send_notification(summary: &str, body: &str, sound: bool) {
    if let Ok(conn) = zbus::Connection::session().await {
        let hints: HashMap<&str, Value<'_>> = HashMap::from([
            ("desktop-entry", Value::from("airbridge")),
            ("category", Value::from("transfer.complete")),
        ]);
        let actions: Vec<&str> = Vec::new();
        let _ = conn
            .call_method(
                Some(NOTIFY_DEST),
                NOTIFY_PATH,
                Some(NOTIFY_IFACE),
                "Notify",
                &(
                    "AirBridge",
                    0u32,
                    "airbridge",
                    summary,
                    body,
                    actions,
                    hints,
                    6000i32,
                ),
            )
            .await;
    }
    if sound {
        play_sound_cue("complete").await;
    }
}

pub struct IncomingNotification<'a> {
    pub transfer_id: u64,
    pub sender: &'a str,
    pub summary_file: &'a str,
    pub file_type: &'a str,
    pub file_count: usize,
    pub total_size_human: &'a str,
    pub sound: bool,
}

/// Shows an interactive KDE notification for an incoming AirDrop transfer with
/// native **Accept** and **Decline** buttons. When the user clicks an action,
/// the callback sends `NotificationAction` on `action_tx`.
pub async fn send_incoming_request_notification(
    req: IncomingNotification<'_>,
    action_tx: mpsc::UnboundedSender<NotificationAction>,
) {
    let IncomingNotification {
        transfer_id,
        sender,
        summary_file,
        file_type,
        file_count,
        total_size_human,
        sound,
    } = req;
    if sound {
        play_sound_cue("message-new-instant").await;
    }

    let Ok(conn) = zbus::Connection::session().await else {
        return;
    };

    let summary = format!("AirBridge: Incoming from {sender}");
    let body = if file_count <= 1 {
        format!("{summary_file} ({file_type}, {total_size_human})")
    } else {
        format!(
            "{summary_file} + {} more ({file_count} files, {total_size_human})",
            file_count - 1
        )
    };

    let actions = vec!["accept", "Accept", "decline", "Decline"];
    let hints: HashMap<&str, Value<'_>> = HashMap::from([
        ("desktop-entry", Value::from("airbridge")),
        ("category", Value::from("transfer")),
        ("urgency", Value::from(2u8)),
    ]);

    let rule = match MatchRule::builder()
        .msg_type(MessageType::Signal)
        .sender(NOTIFY_DEST)
        .and_then(|b| b.interface(NOTIFY_IFACE))
        .and_then(|b| b.member("ActionInvoked"))
    {
        Ok(b) => b.build(),
        Err(_) => return,
    };
    let Ok(mut stream) = zbus::MessageStream::for_match_rule(rule, &conn, Some(16)).await else {
        return;
    };

    let Ok(reply) = conn
        .call_method(
            Some(NOTIFY_DEST),
            NOTIFY_PATH,
            Some(NOTIFY_IFACE),
            "Notify",
            &(
                "AirBridge",
                0u32,
                "airbridge",
                summary.as_str(),
                body.as_str(),
                actions,
                hints,
                30_000i32,
            ),
        )
        .await
    else {
        return;
    };

    let Ok(notif_id) = reply.body().deserialize::<u32>() else {
        return;
    };

    tokio::spawn(async move {
        let _keep = conn;
        let deadline = tokio::time::sleep(std::time::Duration::from_secs(35));
        tokio::pin!(deadline);
        loop {
            tokio::select! {
                () = &mut deadline => break,
                Some(Ok(msg)) = stream.next() => {
                    if let Ok((id, key)) = msg.body().deserialize::<(u32, String)>()
                        && id == notif_id
                    {
                        match key.as_str() {
                            "accept" => {
                                let _ = action_tx.send(NotificationAction::Accept(transfer_id));
                                break;
                            }
                            "decline" => {
                                let _ = action_tx.send(NotificationAction::Decline(transfer_id));
                                break;
                            }
                            _ => {}
                        }
                    }
                }
                else => break,
            }
        }
    });
}

/// Plays a subtle freedesktop sound theme cue if `canberra-gtk-play` is present.
pub async fn play_sound_cue(event_id: &str) {
    let _ = Command::new("canberra-gtk-play")
        .args(["-i", event_id])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

/// Opens a file or folder safely using `xdg-open` (never executes arbitrary binaries directly).
pub fn open_in_desktop(path: &Path) {
    let _ = std::process::Command::new("xdg-open")
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}
