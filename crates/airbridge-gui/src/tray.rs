//! Native KDE Plasma StatusNotifierItem (SNI) system tray using pure-Rust `ksni` over D-Bus.
//!
//! Zero GTK/Qt dependency. Stays alive in the background even when the main Iced window
//! is closed (`minimize_to_tray = true`).

use ksni::menu::{MenuItem, StandardItem};
use ksni::{Icon, ToolTip, Tray, TrayMethods};
use tokio::sync::mpsc;

#[derive(Debug, Clone)]
pub enum TrayAction {
    ToggleEnabled,
    EnableFor10Minutes,
    SendFiles,
    OpenDownloadsFolder,
    OpenApplication,
    OpenSettings,
    Quit,
}

#[derive(Debug, Clone)]
pub struct AirBridgeTray {
    pub active: bool,
    pub status_line: String,
    pub tx: mpsc::UnboundedSender<TrayAction>,
}

impl Tray for AirBridgeTray {
    fn id(&self) -> String {
        "airbridge".into()
    }

    fn title(&self) -> String {
        "AirBridge".into()
    }

    fn icon_name(&self) -> String {
        // Fallback theme name if KDE uses our installed icon, paired with inline ARGB32 pixmap.
        "airbridge".into()
    }

    fn icon_pixmap(&self) -> Vec<Icon> {
        vec![render_tray_icon(self.active)]
    }

    fn tool_tip(&self) -> ToolTip {
        ToolTip {
            title: "AirBridge".into(),
            description: self.status_line.clone(),
            ..Default::default()
        }
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        let _ = self.tx.send(TrayAction::OpenApplication);
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let toggle_label = if self.active {
            "Disable AirBridge"
        } else {
            "Enable AirBridge"
        };
        vec![
            StandardItem {
                label: toggle_label.into(),
                activate: Box::new(|this: &mut Self| {
                    let _ = this.tx.send(TrayAction::ToggleEnabled);
                }),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: "Enable receiving for 10 minutes".into(),
                activate: Box::new(|this: &mut Self| {
                    let _ = this.tx.send(TrayAction::EnableFor10Minutes);
                }),
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            StandardItem {
                label: "Send files...".into(),
                activate: Box::new(|this: &mut Self| {
                    let _ = this.tx.send(TrayAction::SendFiles);
                }),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: "Open downloads folder".into(),
                activate: Box::new(|this: &mut Self| {
                    let _ = this.tx.send(TrayAction::OpenDownloadsFolder);
                }),
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            StandardItem {
                label: "Open AirBridge".into(),
                activate: Box::new(|this: &mut Self| {
                    let _ = this.tx.send(TrayAction::OpenApplication);
                }),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: "Settings".into(),
                activate: Box::new(|this: &mut Self| {
                    let _ = this.tx.send(TrayAction::OpenSettings);
                }),
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            StandardItem {
                label: "Quit".into(),
                activate: Box::new(|this: &mut Self| {
                    let _ = this.tx.send(TrayAction::Quit);
                }),
                ..Default::default()
            }
            .into(),
        ]
    }
}

pub async fn spawn_tray(
    tx: mpsc::UnboundedSender<TrayAction>,
) -> Option<ksni::Handle<AirBridgeTray>> {
    let tray = AirBridgeTray {
        active: false,
        status_line: "AirBridge — Idle".into(),
        tx,
    };
    match tray.spawn().await {
        Ok(handle) => Some(handle),
        Err(e) => {
            tracing::warn!("KDE StatusNotifierItem tray unavailable: {e}");
            None
        }
    }
}

/// Renders a crisp 32x32 ARGB32 (network byte order) AirBridge radar icon directly
/// in memory so the KDE Plasma tray icon always looks sharp even before icon installation.
fn render_tray_icon(active: bool) -> Icon {
    const SIZE: i32 = 32;
    let mut data = vec![0u8; (SIZE * SIZE * 4) as usize];
    let cx = 15.5_f32;
    let cy = 15.5_f32;

    let (bg_r, bg_g, bg_b) = if active {
        (10u8, 132u8, 255u8) // Apple Blue when active
    } else {
        (92u8, 106u8, 132u8) // Calm frosted slate when idle
    };

    for y in 0..SIZE {
        for x in 0..SIZE {
            let dx = x as f32 - cx;
            let dy = y as f32 - cy;
            let dist = (dx * dx + dy * dy).sqrt();
            let idx = ((y * SIZE + x) * 4) as usize;

            if dist > 14.8 {
                continue;
            }
            // Anti-aliased outer circle edge
            let edge_alpha = ((14.8 - dist).clamp(0.0, 1.0) * 255.0) as u8;

            // Draw white concentric AirDrop arcs (upper 270 deg) + center dot
            let in_dot = dist <= 2.3;
            let angle = dy.atan2(dx); // radians
            let in_bottom_gap = angle > 0.85 && angle < 2.29;
            let in_inner_arc = !in_bottom_gap && (dist - 6.0).abs() <= 1.05;
            let in_outer_arc = !in_bottom_gap && (dist - 10.2).abs() <= 1.05;

            if in_dot || in_inner_arc || in_outer_arc {
                data[idx] = edge_alpha;
                data[idx + 1] = 255;
                data[idx + 2] = 255;
                data[idx + 3] = 255;
            } else {
                data[idx] = edge_alpha;
                data[idx + 1] = bg_r;
                data[idx + 2] = bg_g;
                data[idx + 3] = bg_b;
            }
        }
    }

    Icon {
        width: SIZE,
        height: SIZE,
        data,
    }
}
