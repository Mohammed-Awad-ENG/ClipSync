use std::{
    collections::{HashMap, HashSet},
    net::SocketAddr,
    sync::Arc,
    time::Duration,
};

use anyhow::{Context, Result};
use clipsync_proto::{
    derive_device_id, verify_auth_challenge, verify_device_auth, ForwardFrame, OuterControl,
};
use futures_util::{SinkExt, StreamExt};
use mdns_sd::{ServiceDaemon, ServiceInfo};
use rand::RngCore;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use sha2::{Digest, Sha256};
use tokio::{
    net::TcpListener,
    sync::{broadcast, mpsc, Mutex, Semaphore},
};
use tokio_rustls::TlsAcceptor;
use tokio_tungstenite::{accept_async, tungstenite::Message};
use tracing::{debug, info, warn};

use crate::config::LanTlsIdentity;

const SERVICE_TYPE: &str = "_clipsync._tcp.local.";

#[derive(Debug, Clone)]
pub enum LanPeerEvent {
    Connected { device_id: String },
    Disconnected { device_id: String },
}

pub struct MdnsAdvertiser {
    daemon: ServiceDaemon,
    fullname: String,
}

impl MdnsAdvertiser {
    pub fn register(
        device_name: &str,
        port: u16,
        room_id_prefix: &str,
        cert_sha256: &str,
    ) -> Result<Self> {
        let daemon = ServiceDaemon::new()?;
        let host = format!("{device_name}.local.");
        let mut props = HashMap::new();
        props.insert("room".to_string(), room_id_prefix.to_string());
        props.insert("fp".to_string(), cert_sha256.to_string());

        let service_info =
            ServiceInfo::new(SERVICE_TYPE, device_name, &host, "", port, Some(props))?
                .enable_addr_auto();
        let fullname = service_info.get_fullname().to_string();
        daemon.register(service_info)?;
        info!("mDNS advertised {} on port {}", fullname, port);
        Ok(Self { daemon, fullname })
    }

    pub fn shutdown(self) {
        let _ = self.daemon.unregister(&self.fullname);
        let _ = self.daemon.shutdown();
    }
}

pub fn build_tls_acceptor(identity: &LanTlsIdentity) -> Result<TlsAcceptor> {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let certs: Vec<CertificateDer<'static>> =
        rustls_pemfile::certs(&mut identity.cert_pem.as_bytes())
            .collect::<std::result::Result<Vec<_>, _>>()?;
    let key: PrivateKeyDer<'static> =
        rustls_pemfile::private_key(&mut identity.key_pem.as_bytes())?
            .context("missing private key in lan_key.pem")?;

    let cfg = rustls::ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(certs, key)?;
    Ok(TlsAcceptor::from(Arc::new(cfg)))
}

#[allow(clippy::too_many_arguments)]
pub async fn run_lan_server(
    port: u16,
    acceptor: TlsAcceptor,
    expected_room_id: [u8; 32],
    revoked_devices: Arc<std::sync::Mutex<HashSet<String>>>,
    incoming_tx: mpsc::Sender<ForwardFrame>,
    mut outgoing_rx: broadcast::Receiver<Vec<u8>>,
    peer_count_tx: tokio::sync::watch::Sender<usize>,
    peer_event_tx: mpsc::Sender<LanPeerEvent>,
    mut shutdown_rx: tokio::sync::watch::Receiver<bool>,
) -> Result<()> {
    let addr: SocketAddr = format!("0.0.0.0:{port}").parse()?;
    let listener = TcpListener::bind(addr).await?;
    info!("LAN WS-TLS server listening on {}", addr);

    const MAX_LAN_CONNS: usize = 16;
    let conn_sem = Arc::new(Semaphore::new(MAX_LAN_CONNS));
    let active_peers: Arc<Mutex<HashMap<SocketAddr, mpsc::Sender<Message>>>> =
        Arc::new(Mutex::new(HashMap::new()));
    let peers_for_broadcast = Arc::clone(&active_peers);

    let broadcaster = tokio::spawn(async move {
        while let Ok(frame_bytes) = outgoing_rx.recv().await {
            let mut map = peers_for_broadcast.lock().await;
            map.retain(|_, tx| {
                tx.try_send(Message::Binary(frame_bytes.clone().into()))
                    .is_ok()
            });
        }
    });

    loop {
        tokio::select! {
            _ = shutdown_rx.changed() => {
                if *shutdown_rx.borrow() {
                    break;
                }
            }
            accepted = listener.accept() => {
                let Ok((stream, peer_addr)) = accepted else {
                    continue;
                };
                let Ok(permit) = Arc::clone(&conn_sem).try_acquire_owned() else {
                    warn!("LAN connection cap reached ({MAX_LAN_CONNS}), dropping {peer_addr}");
                    continue;
                };
                let acceptor = acceptor.clone();
                let revoked_devices = Arc::clone(&revoked_devices);
                let incoming_tx = incoming_tx.clone();
                let active_peers = Arc::clone(&active_peers);
                let peer_count_tx = peer_count_tx.clone();
                let peer_event_tx = peer_event_tx.clone();

                tokio::spawn(async move {
                    let _permit = permit;
                    if let Err(e) = handle_lan_client(
                        stream,
                        peer_addr,
                        acceptor,
                        expected_room_id,
                        revoked_devices,
                        incoming_tx,
                        active_peers,
                        peer_count_tx,
                        peer_event_tx,
                    ).await {
                        debug!("LAN peer {} ended: {}", peer_addr, e);
                    }
                });
            }
        }
    }

    broadcaster.abort();
    let _ = peer_count_tx.send(0);
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn handle_lan_client(
    stream: tokio::net::TcpStream,
    peer_addr: SocketAddr,
    acceptor: TlsAcceptor,
    expected_room_id: [u8; 32],
    revoked_devices: Arc<std::sync::Mutex<HashSet<String>>>,
    incoming_tx: mpsc::Sender<ForwardFrame>,
    active_peers: Arc<Mutex<HashMap<SocketAddr, mpsc::Sender<Message>>>>,
    peer_count_tx: tokio::sync::watch::Sender<usize>,
    peer_event_tx: mpsc::Sender<LanPeerEvent>,
) -> Result<()> {
    let tls_stream = tokio::time::timeout(Duration::from_secs(10), acceptor.accept(stream))
        .await
        .context("TLS handshake timed out")??;
    let ws = tokio::time::timeout(Duration::from_secs(10), accept_async(tls_stream))
        .await
        .context("WebSocket handshake timed out")??;
    let (mut ws_tx, mut ws_rx) = ws.split();

    let mut nonce = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut nonce);
    let challenge = OuterControl::AuthChallenge {
        nonce: hex::encode(nonce),
        server_ts_ms: 0,
    };
    ws_tx
        .send(Message::Text(serde_json::to_string(&challenge)?.into()))
        .await?;

    let auth_msg = tokio::time::timeout(Duration::from_secs(10), ws_rx.next())
        .await?
        .context("closed before auth")??;
    let Message::Text(txt) = auth_msg else {
        anyhow::bail!("expected text auth_response");
    };
    let OuterControl::AuthResponse {
        room_id,
        room_pk,
        device_id,
        sig,
        device_pk,
        device_sig,
    } = serde_json::from_str(&txt)?
    else {
        anyhow::bail!("unexpected control message");
    };

    let room_id_b: [u8; 32] = hex::decode(room_id)?
        .try_into()
        .map_err(|_| anyhow::anyhow!("bad room_id"))?;
    let room_pk_b: [u8; 32] = hex::decode(room_pk)?
        .try_into()
        .map_err(|_| anyhow::anyhow!("bad room_pk"))?;
    let dev_id_hex = device_id.clone();
    let dev_id_b: [u8; 16] = hex::decode(device_id)?
        .try_into()
        .map_err(|_| anyhow::anyhow!("bad device_id"))?;
    let sig_b: [u8; 64] = hex::decode(sig)?
        .try_into()
        .map_err(|_| anyhow::anyhow!("bad sig"))?;

    let computed_room_id: [u8; 32] = Sha256::digest(room_pk_b).into();
    if room_id_b != expected_room_id || computed_room_id != expected_room_id {
        anyhow::bail!("unauthorized room");
    }
    verify_auth_challenge(&room_pk_b, &nonce, &dev_id_b, &sig_b)?;
    if let (Some(dpk_hex), Some(dsig_hex)) = (device_pk, device_sig) {
        let dpk_b: [u8; 32] = hex::decode(dpk_hex)?
            .try_into()
            .map_err(|_| anyhow::anyhow!("bad device_pk"))?;
        let dsig_b: [u8; 64] = hex::decode(dsig_hex)?
            .try_into()
            .map_err(|_| anyhow::anyhow!("bad device_sig"))?;
        if derive_device_id(&dpk_b) != dev_id_b {
            anyhow::bail!("device_id does not match device_pk");
        }
        verify_device_auth(&dpk_b, &nonce, &room_id_b, &dsig_b)?;
    }
    if revoked_devices.lock().unwrap().contains(&dev_id_hex) {
        anyhow::bail!("device is revoked");
    }

    let _ = peer_event_tx
        .send(LanPeerEvent::Connected {
            device_id: dev_id_hex.clone(),
        })
        .await;

    let (out_tx, mut out_rx) = mpsc::channel::<Message>(64);
    {
        let mut map = active_peers.lock().await;
        map.insert(peer_addr, out_tx.clone());
        let _ = peer_count_tx.send(map.len());
    }

    let ok = OuterControl::AuthOk { peer_count: 1 };
    ws_tx
        .send(Message::Text(serde_json::to_string(&ok)?.into()))
        .await?;

    let writer = tokio::spawn(async move {
        while let Some(msg) = out_rx.recv().await {
            if ws_tx.send(msg).await.is_err() {
                break;
            }
        }
    });

    while let Some(Ok(msg)) = ws_rx.next().await {
        match msg {
            Message::Binary(data) => {
                if let Ok(frame) = ForwardFrame::decode(&data) {
                    if frame.room_id == expected_room_id {
                        let _ = incoming_tx.send(frame).await;
                    }
                } else {
                    warn!("LAN peer sent malformed frame");
                }
            }
            Message::Text(t) => {
                if let Ok(OuterControl::Ping { ts_ms }) = serde_json::from_str(&t) {
                    let pong = serde_json::to_string(&OuterControl::Pong { ts_ms })?;
                    let _ = out_tx.try_send(Message::Text(pong.into()));
                }
            }
            Message::Close(_) => break,
            _ => {}
        }
    }

    writer.abort();
    {
        let mut map = active_peers.lock().await;
        map.remove(&peer_addr);
        let _ = peer_count_tx.send(map.len());
    }
    let _ = peer_event_tx
        .send(LanPeerEvent::Disconnected {
            device_id: dev_id_hex,
        })
        .await;
    Ok(())
}
