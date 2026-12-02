use std::{
    net::SocketAddr,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use axum::{
    extract::{
        ws::{Message, WebSocket, WebSocketUpgrade},
        ConnectInfo, State,
    },
    http::StatusCode,
    response::IntoResponse,
};
use bytes::Bytes;
use clipsync_proto::{
    derive_device_id, verify_auth_challenge, verify_device_auth, ForwardFrame, OuterControl,
};
use futures_util::{SinkExt, StreamExt};
use rand::RngCore;
use sha2::{Digest, Sha256};
use tokio::sync::mpsc;
use tracing::{debug, warn};

use crate::state::RelayState;

pub async fn ws_upgrade_handler(
    ws: WebSocketUpgrade,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    State(state): State<Arc<RelayState>>,
) -> impl IntoResponse {
    let Some(guard) = state.try_acquire_ip(addr.ip()) else {
        return (StatusCode::TOO_MANY_REQUESTS, "too many connections").into_response();
    };
    ws.max_message_size(clipsync_proto::MAX_FRAME_BYTES)
        .on_upgrade(move |socket| handle_ws(socket, state, guard))
}

async fn handle_ws(
    socket: WebSocket,
    state: Arc<RelayState>,
    _ip_guard: crate::state::IpConnGuard,
) {
    let (mut ws_tx, mut ws_rx) = socket.split();

    let mut nonce = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut nonce);
    let server_ts_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64;

    let challenge = OuterControl::AuthChallenge {
        nonce: hex::encode(nonce),
        server_ts_ms,
    };
    let Ok(challenge_json) = serde_json::to_string(&challenge) else {
        return;
    };
    if ws_tx
        .send(Message::Text(challenge_json.into()))
        .await
        .is_err()
    {
        return;
    }

    let auth_msg = match tokio::time::timeout(Duration::from_secs(10), ws_rx.next()).await {
        Ok(Some(Ok(Message::Text(txt)))) => txt,
        _ => {
            state.metrics.auth_failures.inc();
            return;
        }
    };

    let Ok(OuterControl::AuthResponse {
        room_id,
        room_pk,
        device_id,
        sig,
        device_pk,
        device_sig,
    }) = serde_json::from_str::<OuterControl>(&auth_msg)
    else {
        state.metrics.auth_failures.inc();
        let _ = send_auth_err(&mut ws_tx, "bad_request", "expected auth_response").await;
        return;
    };

    let Ok(parsed) = parse_auth_fields(&room_id, &room_pk, &device_id, &sig) else {
        state.metrics.auth_failures.inc();
        let _ = send_auth_err(&mut ws_tx, "invalid_hex", "malformed auth fields").await;
        return;
    };
    let (room_id_bytes, room_pk_bytes, device_id_bytes, sig_bytes) =
        (parsed.room_id, parsed.room_pk, parsed.device_id, parsed.sig);

    let expected_room_id: [u8; 32] = Sha256::digest(room_pk_bytes).into();
    if expected_room_id != room_id_bytes {
        state.metrics.auth_failures.inc();
        let _ = send_auth_err(
            &mut ws_tx,
            "room_mismatch",
            "room_id does not match room_pk",
        )
        .await;
        return;
    }

    if verify_auth_challenge(&room_pk_bytes, &nonce, &device_id_bytes, &sig_bytes).is_err() {
        state.metrics.auth_failures.inc();
        let _ = send_auth_err(&mut ws_tx, "invalid_sig", "signature verification failed").await;
        return;
    }
    if let (Some(dpk_hex), Some(dsig_hex)) = (device_pk, device_sig) {
        let Ok(dpk_vec) = hex::decode(dpk_hex) else {
            state.metrics.auth_failures.inc();
            let _ = send_auth_err(&mut ws_tx, "invalid_device_pk", "bad device_pk hex").await;
            return;
        };
        let Ok(dsig_vec) = hex::decode(dsig_hex) else {
            state.metrics.auth_failures.inc();
            let _ = send_auth_err(&mut ws_tx, "invalid_device_sig", "bad device_sig hex").await;
            return;
        };
        let (Ok(dpk_b), Ok(dsig_b)) = (
            <[u8; 32]>::try_from(dpk_vec),
            <[u8; 64]>::try_from(dsig_vec),
        ) else {
            state.metrics.auth_failures.inc();
            let _ =
                send_auth_err(&mut ws_tx, "invalid_device_auth", "bad device auth length").await;
            return;
        };
        if derive_device_id(&dpk_b) != device_id_bytes
            || verify_device_auth(&dpk_b, &nonce, &room_id_bytes, &dsig_b).is_err()
        {
            state.metrics.auth_failures.inc();
            let _ = send_auth_err(&mut ws_tx, "invalid_device_sig", "device key auth failed").await;
            return;
        }
    }

    let conn_id = state
        .next_conn_id
        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let (out_tx, mut out_rx) = mpsc::channel::<Message>(64);
    let room = state.get_or_create_room(room_id_bytes);

    let buffered_to_flush: Vec<Bytes>;
    let peer_count: usize;
    {
        let mut inner = room.lock().await;
        inner.prune_expired(Duration::from_secs(state.config.buffer_ttl_secs));
        inner
            .peers
            .insert(device_id_bytes, (conn_id, out_tx.clone()));
        peer_count = inner.peers.len();

        // Collect buffered frames not yet delivered to this peer
        buffered_to_flush = inner
            .buffer
            .iter_mut()
            .filter(|f| f.sender_id != device_id_bytes && !f.seen_by.contains(&device_id_bytes))
            .map(|f| {
                f.seen_by.insert(device_id_bytes);
                f.data.clone()
            })
            .collect();
        inner.buffered_bytes = inner.buffer.iter().map(|f| f.data.len()).sum();
    }

    state.metrics.active_connections.inc();
    debug!("peer authenticated in room {}", &room_id[..8]);

    let ok_msg = serde_json::to_string(&OuterControl::AuthOk { peer_count }).unwrap();
    if ws_tx.send(Message::Text(ok_msg.into())).await.is_err() {
        cleanup_peer(&state, &room, &room_id_bytes, &device_id_bytes, conn_id).await;
        return;
    }

    for frame_bytes in buffered_to_flush {
        if ws_tx.send(Message::Binary(frame_bytes)).await.is_err() {
            cleanup_peer(&state, &room, &room_id_bytes, &device_id_bytes, conn_id).await;
            return;
        }
    }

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
                let Ok(frame) = ForwardFrame::decode(&data) else {
                    warn!("dropping malformed binary frame");
                    continue;
                };
                if frame.room_id != room_id_bytes || frame.sender_id != device_id_bytes {
                    warn!("dropping frame with mismatched room_id or sender_id");
                    continue;
                }

                let mut inner = room.lock().await;
                let mut forwarded_count = 0usize;
                let mut delivered_to = std::collections::HashSet::new();
                let mut dead_peers = Vec::new();

                for (&peer_id, &(peer_conn_id, ref peer_tx)) in &inner.peers {
                    if peer_id == device_id_bytes {
                        continue;
                    }
                    match peer_tx.try_send(Message::Binary(data.clone())) {
                        Ok(()) => {
                            forwarded_count += 1;
                            delivered_to.insert(peer_id);
                        }
                        Err(mpsc::error::TrySendError::Full(_)) => {
                            warn!("peer channel full, dropping frame");
                        }
                        Err(mpsc::error::TrySendError::Closed(_)) => {
                            dead_peers.push((peer_id, peer_conn_id));
                        }
                    }
                }
                for (dead_id, dead_conn) in dead_peers {
                    if inner
                        .peers
                        .get(&dead_id)
                        .is_some_and(|(id, _)| *id == dead_conn)
                    {
                        inner.peers.remove(&dead_id);
                    }
                }

                // Buffer per-recipient so offline peers receive missed frames on reconnect
                inner.push_buffered(
                    device_id_bytes,
                    data,
                    delivered_to,
                    state.config.buffer_max_msgs,
                    state.config.buffer_max_bytes,
                    Duration::from_secs(state.config.buffer_ttl_secs),
                );
                if forwarded_count > 0 {
                    state
                        .metrics
                        .frames_forwarded
                        .inc_by(forwarded_count as u64);
                }
            }
            Message::Text(txt) => {
                if let Ok(OuterControl::Ping { ts_ms }) = serde_json::from_str(&txt) {
                    let pong = serde_json::to_string(&OuterControl::Pong { ts_ms }).unwrap();
                    let _ = out_tx.try_send(Message::Text(pong.into()));
                }
            }
            Message::Close(_) => break,
            Message::Ping(_) | Message::Pong(_) => {}
        }
    }

    writer.abort();
    cleanup_peer(&state, &room, &room_id_bytes, &device_id_bytes, conn_id).await;
}

async fn cleanup_peer(
    state: &RelayState,
    room: &tokio::sync::Mutex<crate::state::RoomInner>,
    room_id: &[u8; 32],
    device_id: &[u8; 16],
    conn_id: u64,
) {
    state.metrics.active_connections.dec();
    let mut inner = room.lock().await;
    if inner
        .peers
        .get(device_id)
        .is_some_and(|(id, _)| *id == conn_id)
    {
        inner.peers.remove(device_id);
    }
    inner.prune_expired(Duration::from_secs(state.config.buffer_ttl_secs));
    state.cleanup_room_if_empty(room_id, &inner);
}

async fn send_auth_err(
    ws_tx: &mut futures_util::stream::SplitSink<WebSocket, Message>,
    code: &str,
    message: &str,
) -> Result<(), axum::Error> {
    let err = OuterControl::AuthErr {
        code: code.into(),
        message: message.into(),
    };
    let json = serde_json::to_string(&err).unwrap();
    ws_tx.send(Message::Text(json.into())).await
}

struct ParsedAuthFields {
    room_id: [u8; 32],
    room_pk: [u8; 32],
    device_id: [u8; 16],
    sig: [u8; 64],
}

fn parse_auth_fields(
    room_id: &str,
    room_pk: &str,
    device_id: &str,
    sig: &str,
) -> Result<ParsedAuthFields, ()> {
    let room_id: [u8; 32] = hex::decode(room_id)
        .map_err(|_| ())?
        .try_into()
        .map_err(|_| ())?;
    let room_pk: [u8; 32] = hex::decode(room_pk)
        .map_err(|_| ())?
        .try_into()
        .map_err(|_| ())?;
    let device_id: [u8; 16] = hex::decode(device_id)
        .map_err(|_| ())?
        .try_into()
        .map_err(|_| ())?;
    let sig: [u8; 64] = hex::decode(sig)
        .map_err(|_| ())?
        .try_into()
        .map_err(|_| ())?;
    Ok(ParsedAuthFields {
        room_id,
        room_pk,
        device_id,
        sig,
    })
}
