use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};

use ksni::{menu::StandardItem, Tray, TrayMethods};
use tokio::sync::{mpsc, watch};
use tracing::warn;

use crate::engine::{ConnectionState, EngineCommand, EngineStatus};

struct ClipSyncTray {
    status: Arc<Mutex<EngineStatus>>,
    cmd_tx: mpsc::Sender<EngineCommand>,
    show_window: Arc<AtomicBool>,
    quit_requested: Arc<AtomicBool>,
    pairing_uri: String,
}

impl Tray for ClipSyncTray {
    fn id(&self) -> String {
        "clipsync".into()
    }

    fn title(&self) -> String {
        let st = self.status.lock().unwrap();
        match st.state {
            ConnectionState::Disabled => "ClipSync (Paused)".into(),
            ConnectionState::Connecting => "ClipSync (Connecting...)".into(),
            ConnectionState::ConnectedRelay => "ClipSync (Connected: Relay)".into(),
            ConnectionState::ConnectedLan => "ClipSync (Connected: LAN)".into(),
            ConnectionState::Reconnecting => "ClipSync (Reconnecting...)".into(),
        }
    }

    fn icon_name(&self) -> String {
        let st = self.status.lock().unwrap();
        if st.sync_enabled {
            String::new()
        } else {
            "media-playback-pause".into()
        }
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        let st = self.status.lock().unwrap();
        if !st.sync_enabled {
            return Vec::new();
        }
        const RGBA: &[u8] = include_bytes!("../packaging/tray_icon_48.rgba");
        let mut argb = Vec::with_capacity(RGBA.len());
        for px in RGBA.as_chunks::<4>().0 {
            argb.push(px[3]);
            argb.push(px[0]);
            argb.push(px[1]);
            argb.push(px[2]);
        }
        vec![ksni::Icon {
            width: 48,
            height: 48,
            data: argb,
        }]
    }

    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        let st = self.status.lock().unwrap().clone();
        let status_label = match st.state {
            ConnectionState::Disabled => "Status: Paused (Offline)",
            ConnectionState::Connecting => "Status: Connecting...",
            ConnectionState::ConnectedRelay => "Status: Connected (Relay)",
            ConnectionState::ConnectedLan => "Status: Connected (LAN Direct)",
            ConnectionState::Reconnecting => "Status: Reconnecting...",
        };
        let toggle_label = if st.sync_enabled {
            "Pause Sync (Disconnect)"
        } else {
            "Resume Always-On Sync"
        };

        vec![
            StandardItem {
                label: "Open ClipSync".into(),
                activate: Box::new(|this: &mut Self| {
                    this.show_window.store(true, Ordering::Relaxed);
                }),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: status_label.into(),
                enabled: false,
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: toggle_label.into(),
                activate: Box::new(|this: &mut Self| {
                    let _ = this.cmd_tx.try_send(EngineCommand::Toggle);
                }),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: "Push Clipboard Now".into(),
                enabled: st.sync_enabled,
                activate: Box::new(|this: &mut Self| {
                    let _ = this.cmd_tx.try_send(EngineCommand::PushNow);
                }),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: "Show Pairing Info".into(),
                activate: Box::new(|this: &mut Self| {
                    let _ = notify_rust::Notification::new()
                        .summary("ClipSync Pairing URI")
                        .body(&format!(
                            "Run `clipsync pair` in terminal for QR, or import:\n{}",
                            this.pairing_uri
                        ))
                        .show();
                }),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: "Quit ClipSync".into(),
                activate: Box::new(|this: &mut Self| {
                    this.quit_requested.store(true, Ordering::Relaxed);
                    let _ = this.cmd_tx.try_send(EngineCommand::Shutdown);
                }),
                ..Default::default()
            }
            .into(),
        ]
    }
}

pub async fn spawn_tray(
    mut status_rx: watch::Receiver<EngineStatus>,
    cmd_tx: mpsc::Sender<EngineCommand>,
    show_window: Arc<AtomicBool>,
    quit_requested: Arc<AtomicBool>,
    pairing_uri: String,
) {
    let shared_status = Arc::new(Mutex::new(status_rx.borrow().clone()));
    let tray = ClipSyncTray {
        status: Arc::clone(&shared_status),
        cmd_tx,
        show_window,
        quit_requested,
        pairing_uri,
    };

    let Ok(handle) = tray.spawn().await else {
        warn!("SNI system tray unavailable in this session; running headless");
        return;
    };

    while status_rx.changed().await.is_ok() {
        let latest = status_rx.borrow().clone();
        *shared_status.lock().unwrap() = latest;
        handle.update(|_| {}).await;
    }
}
