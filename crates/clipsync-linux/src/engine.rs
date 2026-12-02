use std::{
    collections::VecDeque,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use anyhow::Result;
use clipsync_proto::{
    compress_if_needed, open_clip, seal_clip, sha256_hex, sign_auth_challenge, ClipDeduplicator,
    ClipFormat, ForwardFrame, InnerMeta, MasterKey, OuterControl,
};
use futures_util::{SinkExt, StreamExt};
use rand::Rng;
use serde::{Deserialize, Serialize};
use tokio::sync::{broadcast, mpsc, watch, Mutex};
use tokio_tungstenite::{connect_async, tungstenite::Message};
use tracing::{debug, info, warn};
use uuid::Uuid;

use crate::{
    clipboard::{ClipboardBackend, ClipboardItem},
    config::{apply_autostart, AppPaths, LanTlsIdentity, LinuxConfig, SavedDevice, ThemeMode},
    image_proc::{png_to_webp, webp_to_png},
    lan::{build_tls_acceptor, run_lan_server, LanPeerEvent, MdnsAdvertiser},
};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionState {
    Disabled,
    Connecting,
    ConnectedRelay,
    ConnectedLan,
    Reconnecting,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EngineStatus {
    pub sync_enabled: bool,
    pub state: ConnectionState,
    pub lan_peers: usize,
    pub relay_url: String,
    pub device_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceStatusEntry {
    pub device_id: String,
    pub device_name: String,
    pub online: bool,
    pub transport: String,
}

pub enum EngineCommand {
    SetEnabled(bool),
    Toggle,
    PushNow,
    SetRelayUrl(String),
    SetNotifications(bool),
    SetSendText(bool),
    SetRunInBackground(bool),
    SetAutoStart(bool),
    SetTheme(ThemeMode),
    RemoveDevice(String),
    Shutdown,
}

pub struct SyncEngine {
    paths: AppPaths,
    config: Mutex<LinuxConfig>,
    master_key: std::sync::Mutex<MasterKey>,
    lan_tls: LanTlsIdentity,
    clipboard: Arc<dyn ClipboardBackend>,
    dedup: Arc<Mutex<ClipDeduplicator>>,
    seq_counter: AtomicU64,
    epoch: u64,
    status_tx: watch::Sender<EngineStatus>,
    cmd_tx: mpsc::Sender<EngineCommand>,
    recent_logs: std::sync::Mutex<VecDeque<String>>,
    devices: std::sync::Mutex<Vec<DeviceStatusEntry>>,
    revoked_devices: Arc<std::sync::Mutex<std::collections::HashSet<String>>>,
    skew_warn_limiter: std::sync::Mutex<SkewWarnLimiter>,
    clock_skew_warning: std::sync::Mutex<Option<String>>,
}

impl SyncEngine {
    pub fn new(
        paths: AppPaths,
        config: LinuxConfig,
        master_key: MasterKey,
        lan_tls: LanTlsIdentity,
        clipboard: Arc<dyn ClipboardBackend>,
    ) -> (
        Arc<Self>,
        mpsc::Receiver<EngineCommand>,
        watch::Receiver<EngineStatus>,
    ) {
        let initial_status = EngineStatus {
            sync_enabled: config.sync_enabled,
            state: if config.sync_enabled {
                ConnectionState::Connecting
            } else {
                ConnectionState::Disabled
            },
            lan_peers: 0,
            relay_url: config.relay_url.clone(),
            device_name: config.device_name.clone(),
        };
        let (status_tx, status_rx) = watch::channel(initial_status);
        let (cmd_tx, cmd_rx) = mpsc::channel(32);

        let epoch = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();

        let initial_devices: Vec<DeviceStatusEntry> = config
            .known_devices
            .iter()
            .filter(|d| !config.revoked_devices.contains(&d.device_id))
            .map(|d| DeviceStatusEntry {
                device_id: d.device_id.clone(),
                device_name: d.device_name.clone(),
                online: false,
                transport: "Saved".into(),
            })
            .collect();
        let revoked_set: std::collections::HashSet<String> =
            config.revoked_devices.iter().cloned().collect();

        let engine = Arc::new(Self {
            paths,
            config: Mutex::new(config),
            master_key: std::sync::Mutex::new(master_key),
            lan_tls,
            clipboard,
            dedup: Arc::new(Mutex::new(ClipDeduplicator::new())),
            seq_counter: AtomicU64::new(1),
            epoch,
            status_tx,
            cmd_tx,
            recent_logs: std::sync::Mutex::new(VecDeque::with_capacity(20)),
            devices: std::sync::Mutex::new(initial_devices),
            revoked_devices: Arc::new(std::sync::Mutex::new(revoked_set)),
            skew_warn_limiter: std::sync::Mutex::new(SkewWarnLimiter::default()),
            clock_skew_warning: std::sync::Mutex::new(None),
        });
        (engine, cmd_rx, status_rx)
    }

    pub fn devices(&self) -> Vec<DeviceStatusEntry> {
        self.devices.lock().unwrap().clone()
    }

    fn mark_device_online(&self, device_id: &str, device_name: Option<&str>, transport: &str) {
        let fallback_name = if device_id.len() >= 6 {
            format!("Android Phone ({})", &device_id[..6])
        } else {
            "Android Phone".to_string()
        };
        let clean_name = device_name.map(str::trim).filter(|s| !s.is_empty());

        let mut devs = self.devices.lock().unwrap();
        if let Some(d) = devs.iter_mut().find(|d| d.device_id == device_id) {
            if let Some(name) = clean_name {
                d.device_name = name.to_string();
            } else if d.device_name.trim().is_empty() || d.device_name == "Phone" {
                d.device_name = fallback_name;
            }
            d.online = true;
            d.transport = transport.to_string();
        } else {
            devs.push(DeviceStatusEntry {
                device_id: device_id.to_string(),
                device_name: clean_name.map(ToString::to_string).unwrap_or(fallback_name),
                online: true,
                transport: transport.to_string(),
            });
        }
    }

    fn mark_device_offline(&self, device_id: &str) {
        let mut devs = self.devices.lock().unwrap();
        if let Some(d) = devs.iter_mut().find(|d| d.device_id == device_id) {
            d.online = false;
            d.transport = "Offline".into();
        }
    }

    pub fn recent_logs(&self) -> Vec<String> {
        self.recent_logs.lock().unwrap().iter().cloned().collect()
    }

    fn append_log(&self, entry: String) {
        let mut logs = self.recent_logs.lock().unwrap();
        logs.push_front(entry);
        while logs.len() > 20 {
            logs.pop_back();
        }
    }

    pub fn command_sender(&self) -> mpsc::Sender<EngineCommand> {
        self.cmd_tx.clone()
    }

    pub fn status(&self) -> EngineStatus {
        self.status_tx.borrow().clone()
    }

    pub fn config_blocking(&self) -> LinuxConfig {
        self.config.blocking_lock().clone()
    }

    pub async fn run(self: Arc<Self>, mut cmd_rx: mpsc::Receiver<EngineCommand>) -> Result<()> {
        let mut active_handle: Option<ActiveSyncTasks> = None;

        if self.config.lock().await.sync_enabled {
            active_handle = Some(self.start_sync_tasks().await?);
        }

        while let Some(cmd) = cmd_rx.recv().await {
            match cmd {
                EngineCommand::SetEnabled(enable) => {
                    let currently_enabled = {
                        let mut cfg = self.config.lock().await;
                        if cfg.sync_enabled == enable {
                            continue;
                        }
                        cfg.sync_enabled = enable;
                        let _ = cfg.save(&self.paths);
                        enable
                    };

                    if currently_enabled {
                        info!("Sync enabled by user");
                        active_handle = Some(self.start_sync_tasks().await?);
                    } else {
                        info!("Sync disabled (paused) by user");
                        if let Some(handle) = active_handle.take() {
                            handle.stop().await;
                        }
                        self.update_status(false, ConnectionState::Disabled, 0);
                    }
                }
                EngineCommand::Toggle => {
                    let current = self.config.lock().await.sync_enabled;
                    let _ = self.cmd_tx.send(EngineCommand::SetEnabled(!current)).await;
                }
                EngineCommand::PushNow => {
                    if let Some(ref handle) = active_handle {
                        let _ = handle.push_trigger_tx.try_send(());
                    }
                }
                EngineCommand::SetRelayUrl(new_url) => {
                    let was_enabled = {
                        let mut cfg = self.config.lock().await;
                        cfg.relay_url = new_url.trim().to_string();
                        let _ = cfg.save(&self.paths);
                        let mut st = self.status_tx.borrow().clone();
                        st.relay_url = cfg.relay_url.clone();
                        let _ = self.status_tx.send(st);
                        cfg.sync_enabled
                    };
                    if let Some(handle) = active_handle.take() {
                        handle.stop().await;
                    }
                    if was_enabled {
                        active_handle = Some(self.start_sync_tasks().await?);
                    }
                }
                EngineCommand::SetNotifications(enabled) => {
                    let mut cfg = self.config.lock().await;
                    cfg.notifications_enabled = enabled;
                    let _ = cfg.save(&self.paths);
                }
                EngineCommand::SetSendText(enabled) => {
                    let mut cfg = self.config.lock().await;
                    cfg.send_text_enabled = enabled;
                    let _ = cfg.save(&self.paths);
                }
                EngineCommand::SetRunInBackground(enabled) => {
                    let mut cfg = self.config.lock().await;
                    cfg.run_in_background = enabled;
                    let _ = cfg.save(&self.paths);
                }
                EngineCommand::SetAutoStart(enabled) => {
                    let mut cfg = self.config.lock().await;
                    cfg.auto_start = enabled;
                    let _ = cfg.save(&self.paths);
                    let _ = apply_autostart(enabled);
                }
                EngineCommand::SetTheme(theme) => {
                    let mut cfg = self.config.lock().await;
                    cfg.theme = theme;
                    let _ = cfg.save(&self.paths);
                }
                EngineCommand::RemoveDevice(device_id) => {
                    self.devices.lock().unwrap().clear();
                    self.revoked_devices
                        .lock()
                        .unwrap()
                        .insert(device_id.clone());
                    let new_mk = MasterKey::generate();
                    if let Err(e) = crate::config::save_master_key(&self.paths, &new_mk) {
                        warn!("failed to rotate master key on device removal: {}", e);
                    } else {
                        *self.master_key.lock().unwrap() = new_mk;
                    }
                    let was_enabled = {
                        let mut cfg = self.config.lock().await;
                        cfg.known_devices.clear();
                        cfg.paired_device_name = None;
                        if !cfg.revoked_devices.contains(&device_id) {
                            cfg.revoked_devices.push(device_id);
                        }
                        let _ = cfg.save(&self.paths);
                        cfg.sync_enabled
                    };
                    if let Some(handle) = active_handle.take() {
                        handle.stop().await;
                    }
                    if was_enabled {
                        match self.start_sync_tasks().await {
                            Ok(h) => active_handle = Some(h),
                            Err(e) => warn!("failed to restart sync after key rotation: {}", e),
                        }
                    }
                }
                EngineCommand::Shutdown => {
                    if let Some(handle) = active_handle.take() {
                        handle.stop().await;
                    }
                    break;
                }
            }
        }

        Ok(())
    }

    fn update_status(&self, sync_enabled: bool, state: ConnectionState, lan_peers: usize) {
        let mut st = self.status_tx.borrow().clone();
        st.sync_enabled = sync_enabled;
        st.state = state;
        st.lan_peers = lan_peers;
        let _ = self.status_tx.send(st);
    }

    pub fn clock_skew_warning(&self) -> Option<String> {
        self.clock_skew_warning.lock().unwrap().clone()
    }

    async fn start_sync_tasks(self: &Arc<Self>) -> Result<ActiveSyncTasks> {
        let mut cfg = self.config.lock().await.clone();
        let device_sk = crate::config::load_or_create_device_key(&self.paths, &mut cfg)?;
        {
            self.config.lock().await.device_id = cfg.device_id.clone();
        }
        let master_key = self.master_key.lock().unwrap().clone();
        let keys = master_key.derive_keys();
        let device_id = cfg.device_id_bytes()?;

        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let (outgoing_tx, _) = broadcast::channel::<Vec<u8>>(64);
        let (incoming_tx, mut incoming_rx) = mpsc::channel::<ForwardFrame>(64);
        let (push_trigger_tx, mut push_trigger_rx) = mpsc::channel::<()>(8);
        let (lan_peers_tx, mut lan_peers_rx) = watch::channel(0usize);
        let (peer_event_tx, mut peer_event_rx) = mpsc::channel::<LanPeerEvent>(32);
        let (relay_connected_tx, mut relay_connected_rx) = watch::channel(false);

        self.update_status(true, ConnectionState::Connecting, 0);

        // 1. mDNS Advertiser
        let room_prefix = hex::encode(&keys.room_id[..6]);
        let mdns = MdnsAdvertiser::register(
            &cfg.device_name,
            cfg.lan_port,
            &room_prefix,
            &self.lan_tls.cert_sha256,
        )
        .ok();

        // 2. LAN WS-TLS Server
        let acceptor = build_tls_acceptor(&self.lan_tls)?;
        let lan_shutdown = shutdown_rx.clone();
        let lan_incoming = incoming_tx.clone();
        let lan_outgoing = outgoing_tx.subscribe();
        let lan_revoked = Arc::clone(&self.revoked_devices);
        let lan_task = tokio::spawn(async move {
            if let Err(e) = run_lan_server(
                cfg.lan_port,
                acceptor,
                keys.room_id,
                lan_revoked,
                lan_incoming,
                lan_outgoing,
                lan_peers_tx,
                peer_event_tx,
                lan_shutdown,
            )
            .await
            {
                warn!("LAN server error: {}", e);
            }
        });

        let engine_peers = Arc::clone(self);
        let outgoing_hello = outgoing_tx.clone();
        let peer_event_task = tokio::spawn(async move {
            while let Some(ev) = peer_event_rx.recv().await {
                match ev {
                    LanPeerEvent::Connected { device_id } => {
                        engine_peers.mark_device_online(&device_id, None, "Wi-Fi");
                        let _ = engine_peers.send_hello(&outgoing_hello).await;
                    }
                    LanPeerEvent::Disconnected { device_id } => {
                        engine_peers.mark_device_offline(&device_id);
                    }
                }
            }
        });

        // 3. Relay WS Client
        let relay_task = tokio::spawn(run_relay_client(
            cfg.relay_url.clone(),
            master_key.clone(),
            device_id,
            device_sk,
            incoming_tx.clone(),
            outgoing_tx.subscribe(),
            relay_connected_tx,
            shutdown_rx.clone(),
        ));

        // 4. Status Aggregator Task
        let engine_status = Arc::clone(self);
        let mut status_shutdown = shutdown_rx.clone();
        let status_task = tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = status_shutdown.changed() => break,
                    _ = lan_peers_rx.changed() => {}
                    _ = relay_connected_rx.changed() => {}
                }
                let lan_n = *lan_peers_rx.borrow();
                let relay_ok = *relay_connected_rx.borrow();
                let st = if lan_n > 0 {
                    ConnectionState::ConnectedLan
                } else if relay_ok {
                    ConnectionState::ConnectedRelay
                } else {
                    ConnectionState::Reconnecting
                };
                engine_status.update_status(true, st, lan_n);
            }
        });

        // 5. Incoming Clip Applier
        let engine_in = Arc::clone(self);
        let enc_key_in = keys.clip_enc_key;
        let in_task = tokio::spawn(async move {
            while let Some(frame) = incoming_rx.recv().await {
                if let Err(e) = engine_in.handle_incoming_frame(&enc_key_in, &frame).await {
                    debug!("ignoring incoming frame: {}", e);
                }
            }
        });

        // 6. Clipboard Watcher + Manual Push
        let engine_watch = Arc::clone(self);
        let mut watch_shutdown = shutdown_rx.clone();
        let outgoing_watch = outgoing_tx.clone();
        let watch_task = tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_millis(350));
            loop {
                tokio::select! {
                    _ = watch_shutdown.changed() => {
                        if *watch_shutdown.borrow() {
                            break;
                        }
                    }
                    _ = interval.tick() => {
                        if let Err(e) = engine_watch.poll_and_send(&outgoing_watch, false).await {
                            warn!("clipboard poll/send failed: {}", e);
                        }
                    }
                    Some(()) = push_trigger_rx.recv() => {
                        if let Err(e) = engine_watch.poll_and_send(&outgoing_watch, true).await {
                            warn!("clipboard push failed: {}", e);
                        }
                    }
                }
            }
        });

        Ok(ActiveSyncTasks {
            shutdown_tx,
            push_trigger_tx,
            mdns,
            handles: vec![
                lan_task,
                peer_event_task,
                relay_task,
                status_task,
                in_task,
                watch_task,
            ],
        })
    }

    async fn poll_and_send(
        &self,
        outgoing_tx: &broadcast::Sender<Vec<u8>>,
        force: bool,
    ) -> Result<()> {
        let clipboard = Arc::clone(&self.clipboard);
        let item_opt = tokio::task::spawn_blocking(move || clipboard.read_current()).await??;
        let Some(item) = item_opt else {
            return Ok(());
        };

        let cfg = self.config.lock().await.clone();
        if matches!(item, ClipboardItem::Text(_)) && !cfg.send_text_enabled {
            return Ok(());
        }

        // Hash raw clipboard bytes BEFORE expensive image decode/WebP re-encode.
        let raw_clip_hash = match &item {
            ClipboardItem::Text(txt) => sha256_hex(txt.as_bytes()),
            ClipboardItem::Png(png) => sha256_hex(png),
        };
        {
            let dedup = self.dedup.lock().await;
            if !force && !dedup.should_send(&raw_clip_hash) {
                return Ok(());
            }
        }
        // For PNGs (especially on X11 where arboard re-encodes RGBA -> PNG),
        // also check the decoded RGBA pixel hash to prevent image bounce-back.
        let rgba_hash = if let ClipboardItem::Png(ref png) = item {
            let png_clone = png.clone();
            tokio::task::spawn_blocking(move || png_rgba_hash(&png_clone))
                .await
                .ok()
                .flatten()
        } else {
            None
        };
        if let Some(ref rh) = rgba_hash {
            let mut dedup = self.dedup.lock().await;
            if !force && !dedup.should_send(rh) {
                dedup.record_sent(raw_clip_hash);
                return Ok(());
            }
        }

        let keys = self.master_key.lock().unwrap().derive_keys();
        let device_id = cfg.device_id_bytes()?;

        let (format, mime, raw_bytes) = match item {
            ClipboardItem::Text(txt) => (
                ClipFormat::Text,
                "text/plain;charset=utf-8".to_string(),
                txt.into_bytes(),
            ),
            ClipboardItem::Png(png) => {
                let webp = tokio::task::spawn_blocking(move || {
                    png_to_webp(&png, cfg.image_max_dim, cfg.webp_quality)
                })
                .await??;
                (ClipFormat::Image, "image/webp".to_string(), webp)
            }
        };

        let hash = sha256_hex(&raw_bytes);
        {
            let mut dedup = self.dedup.lock().await;
            if !force && !dedup.should_send(&hash) {
                dedup.record_sent(raw_clip_hash);
                return Ok(());
            }
            dedup.record_sent(raw_clip_hash);
            dedup.record_sent(hash.clone());
        }

        let (compression, wire_body) = compress_if_needed(format, &raw_bytes)?;
        let ts_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        let seq = self.seq_counter.fetch_add(1, Ordering::Relaxed);

        let meta = InnerMeta {
            msg_id: Uuid::now_v7().to_string(),
            device_id: cfg.device_id,
            device_name: cfg.device_name,
            epoch: self.epoch,
            seq,
            format,
            mime,
            compression,
            sha256: hash,
            ts_ms,
        };

        let frame = seal_clip(
            &keys.clip_enc_key,
            keys.room_id,
            device_id,
            &meta,
            &wire_body,
        )?;
        let encoded = frame.encode()?;
        let _ = outgoing_tx.send(encoded);
        let kind_label = match format {
            ClipFormat::Text => "text",
            ClipFormat::Image => "image",
            ClipFormat::LanInfo => "info",
        };
        self.append_log(format!("Sent {kind_label} to phone"));
        debug!("sent clip seq={} format={:?}", seq, format);
        Ok(())
    }

    async fn send_hello(&self, outgoing_tx: &broadcast::Sender<Vec<u8>>) -> Result<()> {
        let cfg = self.config.lock().await.clone();
        let keys = self.master_key.lock().unwrap().derive_keys();
        let device_id = cfg.device_id_bytes()?;
        let raw_bytes = cfg.device_name.as_bytes().to_vec();
        let ts_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        let seq = self.seq_counter.fetch_add(1, Ordering::Relaxed);
        let meta = InnerMeta {
            msg_id: Uuid::now_v7().to_string(),
            device_id: cfg.device_id,
            device_name: cfg.device_name,
            epoch: self.epoch,
            seq,
            format: ClipFormat::LanInfo,
            mime: "text/plain".into(),
            compression: clipsync_proto::PayloadCompression::None,
            sha256: sha256_hex(&raw_bytes),
            ts_ms,
        };
        let frame = seal_clip(
            &keys.clip_enc_key,
            keys.room_id,
            device_id,
            &meta,
            &raw_bytes,
        )?;
        let _ = outgoing_tx.send(frame.encode()?);
        Ok(())
    }

    async fn handle_incoming_frame(&self, enc_key: &[u8; 32], frame: &ForwardFrame) -> Result<()> {
        let (meta, raw_body) = open_clip(enc_key, frame)?;

        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        if meta.format != ClipFormat::LanInfo && !is_ts_within_window(meta.ts_ms, now_ms) {
            if self
                .skew_warn_limiter
                .lock()
                .unwrap()
                .should_warn(&meta.device_id, now_ms)
            {
                let msg = format_clock_skew_warning(&meta.device_name);
                *self.clock_skew_warning.lock().unwrap() = Some(msg.clone());
                self.append_log(format!("WARN: {msg}"));
                tracing::warn!("{msg}");
            }
            anyhow::bail!("ignoring frame with out-of-window timestamp");
        }

        if self
            .revoked_devices
            .lock()
            .unwrap()
            .contains(&meta.device_id)
        {
            anyhow::bail!("ignoring frame from revoked device {}", meta.device_id);
        }

        self.mark_device_online(&meta.device_id, Some(&meta.device_name), "Connected");
        {
            let mut cfg = self.config.lock().await;
            if meta.format != ClipFormat::LanInfo {
                if cfg.recent_msg_ids.contains(&meta.msg_id) {
                    return Ok(());
                }
                if let Some(&(last_epoch, last_seq)) = cfg.last_seq_by_device.get(&meta.device_id) {
                    if meta.epoch < last_epoch || (meta.epoch == last_epoch && meta.seq <= last_seq)
                    {
                        return Ok(());
                    }
                }
            }
            let mut changed = false;
            if let Some(existing) = cfg
                .known_devices
                .iter_mut()
                .find(|d| d.device_id == meta.device_id)
            {
                if existing.device_name != meta.device_name {
                    existing.device_name = meta.device_name.clone();
                    changed = true;
                }
            } else {
                cfg.known_devices.push(SavedDevice {
                    device_id: meta.device_id.clone(),
                    device_name: meta.device_name.clone(),
                });
                changed = true;
            }
            if cfg.paired_device_name.as_deref() != Some(meta.device_name.as_str()) {
                cfg.paired_device_name = Some(meta.device_name.clone());
                changed = true;
            }
            if changed {
                let _ = cfg.save(&self.paths);
            }
        }

        if meta.format == ClipFormat::LanInfo {
            return Ok(());
        }

        {
            let dedup = self.dedup.lock().await;
            if !dedup.should_apply(
                &meta.msg_id,
                &meta.device_id,
                meta.epoch,
                meta.seq,
                &meta.sha256,
            ) {
                return Ok(());
            }
        }

        let mut local_png_hash: Option<String> = None;
        let mut local_rgba_hash: Option<String> = None;
        let item = match meta.format {
            ClipFormat::Text => {
                let txt = String::from_utf8(raw_body)?;
                ClipboardItem::Text(txt)
            }
            ClipFormat::Image => {
                let (png, rh) = tokio::task::spawn_blocking(move || -> Result<_> {
                    let png = webp_to_png(&raw_body)?;
                    let rh = png_rgba_hash(&png);
                    Ok((png, rh))
                })
                .await??;
                local_png_hash = Some(sha256_hex(&png));
                local_rgba_hash = rh;
                ClipboardItem::Png(png)
            }
            ClipFormat::LanInfo => return Ok(()),
        };

        let clipboard = Arc::clone(&self.clipboard);
        tokio::task::spawn_blocking(move || clipboard.write_item(&item)).await??;

        {
            let mut dedup = self.dedup.lock().await;
            if let Some(png_hash) = local_png_hash {
                dedup.record_sent(png_hash);
            }
            if let Some(rh) = local_rgba_hash {
                dedup.record_sent(rh);
            }
            dedup.record_applied(
                meta.msg_id.clone(),
                meta.device_id.clone(),
                meta.epoch,
                meta.seq,
                meta.sha256,
            );
        }
        {
            let mut cfg = self.config.lock().await;
            cfg.recent_msg_ids.push(meta.msg_id);
            if cfg.recent_msg_ids.len() > 256 {
                let overflow = cfg.recent_msg_ids.len() - 256;
                cfg.recent_msg_ids.drain(0..overflow);
            }
            let entry = cfg
                .last_seq_by_device
                .entry(meta.device_id.clone())
                .or_insert((0, 0));
            if meta.epoch > entry.0 || (meta.epoch == entry.0 && meta.seq > entry.1) {
                *entry = (meta.epoch, meta.seq);
            }
            let _ = cfg.save(&self.paths);
        }
        let kind_label = match meta.format {
            ClipFormat::Text => "text",
            ClipFormat::Image => "image",
            ClipFormat::LanInfo => "info",
        };
        self.append_log(format!("Received {kind_label} from {}", meta.device_name));

        let notify_enabled = {
            let mut cfg = self.config.lock().await;
            if cfg.paired_device_name.as_deref() != Some(meta.device_name.as_str()) {
                cfg.paired_device_name = Some(meta.device_name.clone());
                let _ = cfg.save(&self.paths);
            }
            cfg.notifications_enabled
        };

        if notify_enabled {
            let sender = meta.device_name.clone();
            let body = format!("Copied {kind_label} from {sender} to your clipboard.");
            tokio::spawn(async move {
                let _ = notify_rust::Notification::new()
                    .summary("ClipSync")
                    .body(&body)
                    .timeout(notify_rust::Timeout::Milliseconds(3000))
                    .show();
            });
        }
        info!("applied incoming clip from {}", meta.device_name);
        Ok(())
    }
}

struct ActiveSyncTasks {
    shutdown_tx: watch::Sender<bool>,
    push_trigger_tx: mpsc::Sender<()>,
    mdns: Option<MdnsAdvertiser>,
    handles: Vec<tokio::task::JoinHandle<()>>,
}

impl ActiveSyncTasks {
    async fn stop(self) {
        let _ = self.shutdown_tx.send(true);
        if let Some(mdns) = self.mdns {
            tokio::task::spawn_blocking(move || mdns.shutdown());
        }
        for h in self.handles {
            h.abort();
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_relay_client(
    relay_url: String,
    master_key: MasterKey,
    device_id: [u8; 16],
    device_sk: [u8; 32],
    incoming_tx: mpsc::Sender<ForwardFrame>,
    mut outgoing_rx: broadcast::Receiver<Vec<u8>>,
    relay_connected_tx: watch::Sender<bool>,
    mut shutdown_rx: watch::Receiver<bool>,
) {
    if relay_url.trim().is_empty() {
        info!("No relay configured. Same-network sync still works.");
        let _ = relay_connected_tx.send(false);
        return;
    }
    let mut backoff_secs = 1u64;

    loop {
        if *shutdown_rx.borrow() {
            break;
        }

        match connect_and_run_relay(
            &relay_url,
            &master_key,
            device_id,
            device_sk,
            &incoming_tx,
            &mut outgoing_rx,
            &relay_connected_tx,
            &mut shutdown_rx,
        )
        .await
        {
            Ok(()) => break,
            Err(e) => {
                let _ = relay_connected_tx.send(false);
                warn!(
                    "relay connection ended: {} (retrying in ~{}s)",
                    e, backoff_secs
                );
                let jitter_ms = rand::thread_rng().gen_range(0..500);
                let sleep = Duration::from_secs(backoff_secs) + Duration::from_millis(jitter_ms);
                tokio::select! {
                    _ = shutdown_rx.changed() => break,
                    _ = tokio::time::sleep(sleep) => {}
                }
                backoff_secs = (backoff_secs * 2).min(30);
            }
        }
    }
    let _ = relay_connected_tx.send(false);
}

#[allow(clippy::too_many_arguments)]
async fn connect_and_run_relay(
    relay_url: &str,
    master_key: &MasterKey,
    device_id: [u8; 16],
    device_sk: [u8; 32],
    incoming_tx: &mpsc::Sender<ForwardFrame>,
    outgoing_rx: &mut broadcast::Receiver<Vec<u8>>,
    relay_connected_tx: &watch::Sender<bool>,
    shutdown_rx: &mut watch::Receiver<bool>,
) -> Result<()> {
    let (ws, _) = connect_async(relay_url).await?;
    let (mut ws_tx, mut ws_rx) = ws.split();

    let challenge_msg = ws_rx
        .next()
        .await
        .ok_or_else(|| anyhow::anyhow!("relay closed before challenge"))??;
    let Message::Text(txt) = challenge_msg else {
        anyhow::bail!("expected text challenge");
    };
    let OuterControl::AuthChallenge { nonce, .. } = serde_json::from_str(&txt)? else {
        anyhow::bail!("expected AuthChallenge");
    };

    let nonce_b: [u8; 32] = hex::decode(nonce)?
        .try_into()
        .map_err(|_| anyhow::anyhow!("bad nonce"))?;
    let keys = master_key.derive_keys();
    let sig = sign_auth_challenge(&keys.signing_key, &nonce_b, &device_id);
    let dpk = clipsync_proto::device_pk_from_seed(&device_sk);
    let dsig = clipsync_proto::sign_device_auth_from_seed(&device_sk, &nonce_b, &keys.room_id);
    let resp = OuterControl::AuthResponse {
        room_id: hex::encode(keys.room_id),
        room_pk: hex::encode(keys.room_pk),
        device_id: hex::encode(device_id),
        sig: hex::encode(sig),
        device_pk: hex::encode(dpk),
        device_sig: hex::encode(dsig),
    };
    ws_tx
        .send(Message::Text(serde_json::to_string(&resp)?.into()))
        .await?;

    let ok_msg = ws_rx
        .next()
        .await
        .ok_or_else(|| anyhow::anyhow!("relay closed before AuthOk"))??;
    let Message::Text(ok_txt) = ok_msg else {
        anyhow::bail!("expected AuthOk");
    };
    match serde_json::from_str::<OuterControl>(&ok_txt)? {
        OuterControl::AuthOk { .. } => {
            let _ = relay_connected_tx.send(true);
            info!("connected & authenticated to relay {}", relay_url);
        }
        OuterControl::AuthErr { code, message } => {
            anyhow::bail!("relay auth error ({}): {}", code, message);
        }
        _ => anyhow::bail!("unexpected auth response"),
    }

    let mut ping_interval = tokio::time::interval(Duration::from_secs(15));
    ping_interval.tick().await;

    loop {
        tokio::select! {
            _ = shutdown_rx.changed() => {
                if *shutdown_rx.borrow() {
                    let _ = ws_tx.send(Message::Close(None)).await;
                    return Ok(());
                }
            }
            _ = ping_interval.tick() => {
                let ts_ms = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64;
                let ping = serde_json::to_string(&OuterControl::Ping { ts_ms })?;
                ws_tx.send(Message::Text(ping.into())).await?;
            }
            res = outgoing_rx.recv() => {
                if let Ok(frame_bytes) = res {
                    ws_tx.send(Message::Binary(frame_bytes.into())).await?;
                }
            }
            msg_opt = ws_rx.next() => {
                let Some(Ok(msg)) = msg_opt else {
                    anyhow::bail!("relay socket closed");
                };
                match msg {
                    Message::Binary(data) => {
                        if let Ok(frame) = ForwardFrame::decode(&data) {
                            let _ = incoming_tx.send(frame).await;
                        }
                    }
                    Message::Close(_) => anyhow::bail!("relay sent close"),
                    _ => {}
                }
            }
        }
    }
}

fn png_rgba_hash(png: &[u8]) -> Option<String> {
    let img = image::load_from_memory_with_format(png, image::ImageFormat::Png).ok()?;
    let rgba = img.to_rgba8();
    Some(sha256_hex(rgba.as_raw()))
}

pub const MAX_FUTURE_SKEW_MS: u64 = 300_000;
pub const MAX_PAST_AGE_MS: u64 = 86_400_000;
pub const SKEW_WARN_COOLDOWN_MS: u64 = 600_000;

pub fn is_ts_within_window(ts_ms: u64, now_ms: u64) -> bool {
    ts_ms <= now_ms.saturating_add(MAX_FUTURE_SKEW_MS)
        && now_ms.saturating_sub(ts_ms) <= MAX_PAST_AGE_MS
}

pub fn format_clock_skew_warning(device_name: &str) -> String {
    format!(
        "Clip from {device_name} was ignored: the clocks on your devices differ by more than 5 minutes. Check the date and time on both devices."
    )
}

#[derive(Default)]
pub struct SkewWarnLimiter {
    last_warn_by_device: std::collections::HashMap<String, u64>,
}

impl SkewWarnLimiter {
    pub fn should_warn(&mut self, device_id: &str, now_ms: u64) -> bool {
        if let Some(&prev) = self.last_warn_by_device.get(device_id) {
            if now_ms.saturating_sub(prev) < SKEW_WARN_COOLDOWN_MS {
                return false;
            }
        }
        self.last_warn_by_device
            .insert(device_id.to_string(), now_ms);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_ts_window_boundaries() {
        let now = 1_700_000_000_000u64;
        // Exactly 5 minutes in the future -> accepted
        assert!(is_ts_within_window(now + 300_000, now));
        // 5 minutes + 1 second in the future -> rejected
        assert!(!is_ts_within_window(now + 301_000, now));
        // Exactly 24 hours old -> accepted
        assert!(is_ts_within_window(now - 86_400_000, now));
        // 24 hours + 1 second old -> rejected
        assert!(!is_ts_within_window(now - 86_401_000, now));
    }

    #[test]
    fn test_skew_warn_rate_limit() {
        let mut limiter = SkewWarnLimiter::default();
        let t0 = 1_700_000_000_000u64;
        assert!(limiter.should_warn("dev1", t0));
        assert!(!limiter.should_warn("dev1", t0 + 599_999));
        assert!(limiter.should_warn("dev2", t0 + 1_000));
        assert!(limiter.should_warn("dev1", t0 + 600_000));
    }
}
