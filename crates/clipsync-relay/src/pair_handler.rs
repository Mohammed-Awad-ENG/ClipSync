use std::{
    net::SocketAddr,
    sync::Arc,
    time::{Duration, Instant},
};

use axum::{
    extract::{
        ws::{Message, WebSocket, WebSocketUpgrade},
        ConnectInfo, State,
    },
    http::{HeaderMap, StatusCode},
    response::IntoResponse,
};
use clipsync_proto::PairControl;
use futures_util::{SinkExt, StreamExt};
use rand::Rng;
use tokio::sync::mpsc;

use crate::state::{PairSession, RelayState};

const PAIR_TTL: Duration = Duration::from_secs(120);
const CODE_ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";

pub fn client_ip_from_headers(
    headers: &HeaderMap,
    peer: std::net::IpAddr,
    trusted_proxies: &[crate::config::TrustedProxy],
) -> std::net::IpAddr {
    let is_trusted = |ip: std::net::IpAddr| trusted_proxies.iter().any(|p| p.contains(ip));
    if !is_trusted(peer) {
        return peer;
    }
    if let Some(xff) = headers.get("x-forwarded-for").and_then(|v| v.to_str().ok()) {
        for part in xff.split(',').rev().map(str::trim) {
            if let Ok(ip) = part.parse::<std::net::IpAddr>() {
                if !is_trusted(ip) {
                    return ip;
                }
            }
        }
        return peer;
    }
    if let Some(xri) = headers.get("x-real-ip").and_then(|v| v.to_str().ok()) {
        if let Ok(ip) = xri.trim().parse::<std::net::IpAddr>() {
            return ip;
        }
    }
    peer
}

pub async fn pair_upgrade_handler(
    ws: WebSocketUpgrade,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    State(state): State<Arc<RelayState>>,
) -> impl IntoResponse {
    let client_ip = client_ip_from_headers(&headers, addr.ip(), &state.config.trusted_proxies);
    if state.is_pair_rate_limited(client_ip) {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            "too many failed pairing attempts",
        )
            .into_response();
    }
    let Some(guard) = state.try_acquire_ip(client_ip) else {
        return (StatusCode::TOO_MANY_REQUESTS, "too many connections").into_response();
    };
    ws.max_message_size(64 * 1024)
        .on_upgrade(move |socket| handle_pair(socket, state, guard, client_ip))
}

fn generate_pair_code() -> String {
    let mut rng = rand::thread_rng();
    (0..6)
        .map(|_| {
            let idx = rng.gen_range(0..CODE_ALPHABET.len());
            CODE_ALPHABET[idx] as char
        })
        .collect()
}

async fn handle_pair(
    socket: WebSocket,
    state: Arc<RelayState>,
    _ip_guard: crate::state::IpConnGuard,
    peer_ip: std::net::IpAddr,
) {
    let (mut ws_tx, mut ws_rx) = socket.split();

    let first_msg = match tokio::time::timeout(Duration::from_secs(10), ws_rx.next()).await {
        Ok(Some(Ok(Message::Text(txt)))) => txt,
        _ => return,
    };

    let Ok(ctrl) = serde_json::from_str::<PairControl>(&first_msg) else {
        return;
    };

    let (out_tx, mut out_rx) = mpsc::channel::<Message>(16);
    let writer = tokio::spawn(async move {
        while let Some(msg) = out_rx.recv().await {
            if ws_tx.send(msg).await.is_err() {
                break;
            }
        }
    });

    match ctrl {
        PairControl::CreateSession {
            pk_commit,
            device_name,
        } => {
            let mut code = generate_pair_code();
            while state.pair_sessions.contains_key(&code) {
                code = generate_pair_code();
            }

            let session = Arc::new(tokio::sync::Mutex::new(PairSession {
                initiator_tx: out_tx.clone(),
                initiator_pk_commit: pk_commit,
                initiator_device_name: device_name,
                joiner_tx: None,
                created_at: Instant::now(),
                failed_attempts: 0,
            }));
            state
                .pair_sessions
                .insert(code.clone(), Arc::clone(&session));
            state
                .metrics
                .active_pair_sessions
                .set(state.pair_sessions.len() as i64);

            let created = serde_json::to_string(&PairControl::SessionCreated {
                code: code.clone(),
                expires_in_secs: PAIR_TTL.as_secs(),
            })
            .unwrap();
            let _ = out_tx.send(Message::Text(created.into())).await;

            // Relay messages from initiator to joiner until TTL or disconnect
            let _ = tokio::time::timeout(PAIR_TTL, async {
                while let Some(Ok(Message::Text(txt))) = ws_rx.next().await {
                    let guard = session.lock().await;
                    if let Some(jtx) = &guard.joiner_tx {
                        let _ = jtx.try_send(Message::Text(txt));
                    }
                }
            })
            .await;

            state.pair_sessions.remove(&code);
            state
                .metrics
                .active_pair_sessions
                .set(state.pair_sessions.len() as i64);
        }
        PairControl::JoinSession {
            code,
            pk_commit,
            device_name,
        } => {
            let normalized = code.trim().to_uppercase().replace('-', "");
            let Some(session_entry) = state.pair_sessions.get(&normalized) else {
                state.record_pair_failure(peer_ip);
                let err = serde_json::to_string(&PairControl::PairError {
                    code: "not_found".into(),
                    message: "pairing session not found or expired".into(),
                })
                .unwrap();
                let _ = out_tx.send(Message::Text(err.into())).await;
                tokio::time::sleep(Duration::from_millis(250)).await;
                writer.abort();
                return;
            };
            let session = Arc::clone(session_entry.value());
            drop(session_entry);

            let (initiator_tx, init_pk_commit, init_name) = {
                let mut guard = session.lock().await;
                if guard.created_at.elapsed() > PAIR_TTL {
                    let err = serde_json::to_string(&PairControl::PairError {
                        code: "expired".into(),
                        message: "pairing session expired".into(),
                    })
                    .unwrap();
                    let _ = out_tx.send(Message::Text(err.into())).await;
                    writer.abort();
                    return;
                }
                if guard.joiner_tx.is_some() || guard.failed_attempts >= 5 {
                    guard.failed_attempts = guard.failed_attempts.saturating_add(1);
                    state.record_pair_failure(peer_ip);
                    let err = serde_json::to_string(&PairControl::PairError {
                        code: "locked".into(),
                        message: "session already occupied or locked".into(),
                    })
                    .unwrap();
                    let _ = out_tx.send(Message::Text(err.into())).await;
                    writer.abort();
                    return;
                }
                guard.joiner_tx = Some(out_tx.clone());
                (
                    guard.initiator_tx.clone(),
                    guard.initiator_pk_commit.clone(),
                    guard.initiator_device_name.clone(),
                )
            };

            let joined_for_init = serde_json::to_string(&PairControl::PeerJoined {
                pk_commit,
                device_name,
            })
            .unwrap();
            let _ = initiator_tx
                .send(Message::Text(joined_for_init.into()))
                .await;

            let joined_for_joiner = serde_json::to_string(&PairControl::PeerJoined {
                pk_commit: init_pk_commit,
                device_name: init_name,
            })
            .unwrap();
            let _ = out_tx.send(Message::Text(joined_for_joiner.into())).await;

            let _ = tokio::time::timeout(PAIR_TTL, async {
                while let Some(Ok(Message::Text(txt))) = ws_rx.next().await {
                    if initiator_tx.send(Message::Text(txt)).await.is_err() {
                        break;
                    }
                }
            })
            .await;
        }
        _ => {}
    }

    writer.abort();
}
