use std::net::SocketAddr;

use clipsync_proto::{
    compute_sas, decrypt_aead, derive_pairing_key, encrypt_aead, open_clip, random_nonce,
    seal_clip, sha256_hex, sign_auth_challenge, ClipFormat, ForwardFrame, InnerMeta, MasterKey,
    OuterControl, PairControl, PayloadCompression,
};
use clipsync_relay::{build_router, config::RelayConfig, state::RelayState};
use futures_util::{SinkExt, StreamExt};
use tokio::net::TcpListener;
use tokio_tungstenite::{connect_async, tungstenite::Message};
use x25519_dalek::{EphemeralSecret, PublicKey};

async fn spawn_relay() -> SocketAddr {
    let state = RelayState::new(RelayConfig::default());
    let app = build_router(state);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
        .unwrap();
    });
    addr
}

async fn connect_and_auth(
    addr: SocketAddr,
    mk: &MasterKey,
    device_id: [u8; 16],
) -> tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>> {
    let url = format!("ws://{addr}/ws");
    let (mut ws, _) = connect_async(url).await.unwrap();

    let challenge_txt = match ws.next().await.unwrap().unwrap() {
        Message::Text(t) => t,
        other => panic!("expected text challenge, got {other:?}"),
    };
    let OuterControl::AuthChallenge { nonce, .. } = serde_json::from_str(&challenge_txt).unwrap()
    else {
        panic!("expected AuthChallenge");
    };
    let nonce_bytes: [u8; 32] = hex::decode(nonce).unwrap().try_into().unwrap();
    let keys = mk.derive_keys();
    let mut dseed = [0u8; 32];
    dseed[..16].copy_from_slice(&device_id);
    let dpk = clipsync_proto::device_pk_from_seed(&dseed);
    let actual_id = clipsync_proto::derive_device_id(&dpk);
    let sig = sign_auth_challenge(&keys.signing_key, &nonce_bytes, &actual_id);
    let dsig = clipsync_proto::sign_device_auth_from_seed(&dseed, &nonce_bytes, &keys.room_id);

    let resp = OuterControl::AuthResponse {
        room_id: hex::encode(keys.room_id),
        room_pk: hex::encode(keys.room_pk),
        device_id: hex::encode(actual_id),
        sig: hex::encode(sig),
        device_pk: hex::encode(dpk),
        device_sig: hex::encode(dsig),
    };
    ws.send(Message::Text(serde_json::to_string(&resp).unwrap().into()))
        .await
        .unwrap();

    let ok_txt = match ws.next().await.unwrap().unwrap() {
        Message::Text(t) => t,
        other => panic!("expected AuthOk, got {other:?}"),
    };
    assert!(matches!(
        serde_json::from_str::<OuterControl>(&ok_txt).unwrap(),
        OuterControl::AuthOk { .. }
    ));
    ws
}

#[tokio::test]
async fn test_relay_forwarding_and_offline_catchup() {
    let addr = spawn_relay().await;
    let mk = MasterKey::generate();
    let keys = mk.derive_keys();

    let dev_a_seed = [0x01; 16];
    let dev_b_seed = [0x02; 16];
    let dev_a = {
        let mut s = [0u8; 32];
        s[..16].copy_from_slice(&dev_a_seed);
        clipsync_proto::derive_device_id(&clipsync_proto::device_pk_from_seed(&s))
    };
    let dev_b = {
        let mut s = [0u8; 32];
        s[..16].copy_from_slice(&dev_b_seed);
        clipsync_proto::derive_device_id(&clipsync_proto::device_pk_from_seed(&s))
    };

    let mut ws_a = connect_and_auth(addr, &mk, dev_a_seed).await;

    // Peer A sends while Peer B is offline -> should buffer
    let body = b"buffered clip from linux";
    let meta = InnerMeta {
        msg_id: "msg-1".into(),
        device_id: hex::encode(dev_a),
        device_name: "linux".into(),
        epoch: 1,
        seq: 1,
        format: ClipFormat::Text,
        mime: "text/plain;charset=utf-8".into(),
        compression: PayloadCompression::None,
        sha256: sha256_hex(body),
        ts_ms: 1_700_000_000_000,
    };
    let frame = seal_clip(&keys.clip_enc_key, keys.room_id, dev_a, &meta, body).unwrap();
    ws_a.send(Message::Binary(frame.encode().unwrap().into()))
        .await
        .unwrap();

    tokio::time::sleep(std::time::Duration::from_millis(50)).await;

    // Peer B connects -> receives buffered frame immediately
    let mut ws_b = connect_and_auth(addr, &mk, dev_b_seed).await;
    let msg = ws_b.next().await.unwrap().unwrap();
    let Message::Binary(bin) = msg else {
        panic!("expected binary catch-up frame");
    };
    let decoded = ForwardFrame::decode(&bin).unwrap();
    let (dec_meta, dec_body) = open_clip(&keys.clip_enc_key, &decoded).unwrap();
    assert_eq!(dec_meta.msg_id, "msg-1");
    assert_eq!(dec_body, body);

    // Live forward B -> A
    let body2 = b"live clip from android";
    let meta2 = InnerMeta {
        msg_id: "msg-2".into(),
        device_id: hex::encode(dev_b),
        device_name: "android".into(),
        epoch: 1,
        seq: 1,
        format: ClipFormat::Text,
        mime: "text/plain;charset=utf-8".into(),
        compression: PayloadCompression::None,
        sha256: sha256_hex(body2),
        ts_ms: 1_700_000_000_100,
    };
    let frame2 = seal_clip(&keys.clip_enc_key, keys.room_id, dev_b, &meta2, body2).unwrap();
    ws_b.send(Message::Binary(frame2.encode().unwrap().into()))
        .await
        .unwrap();

    let msg2 = ws_a.next().await.unwrap().unwrap();
    let Message::Binary(bin2) = msg2 else {
        panic!("expected live binary frame");
    };
    let decoded2 = ForwardFrame::decode(&bin2).unwrap();
    let (_, dec_body2) = open_clip(&keys.clip_enc_key, &decoded2).unwrap();
    assert_eq!(dec_body2, body2);
}

#[tokio::test]
async fn test_relay_auth_rejects_forged_signature() {
    let addr = spawn_relay().await;
    let mk = MasterKey::generate();
    let keys = mk.derive_keys();

    let (mut ws, _) = connect_async(format!("ws://{addr}/ws")).await.unwrap();
    let _ = ws.next().await.unwrap().unwrap();

    let forged = OuterControl::AuthResponse {
        room_id: hex::encode(keys.room_id),
        room_pk: hex::encode(keys.room_pk),
        device_id: hex::encode([0x99; 16]),
        sig: hex::encode([0x00; 64]),
        device_pk: hex::encode([0x11; 32]),
        device_sig: hex::encode([0x00; 64]),
    };
    ws.send(Message::Text(
        serde_json::to_string(&forged).unwrap().into(),
    ))
    .await
    .unwrap();

    let reply = ws.next().await.unwrap().unwrap();
    let Message::Text(txt) = reply else {
        panic!("expected AuthErr text");
    };
    assert!(matches!(
        serde_json::from_str::<OuterControl>(&txt).unwrap(),
        OuterControl::AuthErr { .. }
    ));
}

#[tokio::test]
async fn test_relay_pair_rendezvous_ecdh_and_key_transfer() {
    let addr = spawn_relay().await;
    let master_key = MasterKey::generate();

    let (mut init_ws, _) = connect_async(format!("ws://{addr}/pair")).await.unwrap();
    let init_sec = EphemeralSecret::random_from_rng(rand::thread_rng());
    let init_pk = PublicKey::from(&init_sec);
    let init_commit = clipsync_proto::sha256_hex(init_pk.as_bytes());

    init_ws
        .send(Message::Text(
            serde_json::to_string(&PairControl::CreateSession {
                pk_commit: init_commit.clone(),
                device_name: "linux".into(),
            })
            .unwrap()
            .into(),
        ))
        .await
        .unwrap();

    let created_txt = init_ws.next().await.unwrap().unwrap().into_text().unwrap();
    let PairControl::SessionCreated { code, .. } = serde_json::from_str(&created_txt).unwrap()
    else {
        panic!("expected SessionCreated");
    };

    let (mut join_ws, _) = connect_async(format!("ws://{addr}/pair")).await.unwrap();
    let join_sec = EphemeralSecret::random_from_rng(rand::thread_rng());
    let join_pk = PublicKey::from(&join_sec);
    let join_commit = clipsync_proto::sha256_hex(join_pk.as_bytes());

    join_ws
        .send(Message::Text(
            serde_json::to_string(&PairControl::JoinSession {
                code,
                pk_commit: join_commit.clone(),
                device_name: "android".into(),
            })
            .unwrap()
            .into(),
        ))
        .await
        .unwrap();

    let peer_joined_txt = init_ws.next().await.unwrap().unwrap().into_text().unwrap();
    let PairControl::PeerJoined {
        pk_commit: got_join_commit,
        ..
    } = serde_json::from_str(&peer_joined_txt).unwrap()
    else {
        panic!("expected PeerJoined");
    };
    assert_eq!(got_join_commit, join_commit);

    let joined_init_txt = join_ws.next().await.unwrap().unwrap().into_text().unwrap();
    assert!(matches!(
        serde_json::from_str::<PairControl>(&joined_init_txt).unwrap(),
        PairControl::PeerJoined { pk_commit, .. } if pk_commit == init_commit
    ));

    init_ws
        .send(Message::Text(
            serde_json::to_string(&PairControl::RevealPk {
                pk: hex::encode(init_pk.as_bytes()),
            })
            .unwrap()
            .into(),
        ))
        .await
        .unwrap();
    join_ws
        .send(Message::Text(
            serde_json::to_string(&PairControl::RevealPk {
                pk: hex::encode(join_pk.as_bytes()),
            })
            .unwrap()
            .into(),
        ))
        .await
        .unwrap();

    let reveal_join_txt = init_ws.next().await.unwrap().unwrap().into_text().unwrap();
    let PairControl::RevealPk { pk: join_pk_hex } = serde_json::from_str(&reveal_join_txt).unwrap()
    else {
        panic!("expected RevealPk");
    };
    let join_pk_bytes: [u8; 32] = hex::decode(join_pk_hex).unwrap().try_into().unwrap();
    assert_eq!(clipsync_proto::sha256_hex(&join_pk_bytes), join_commit);

    let reveal_init_txt = join_ws.next().await.unwrap().unwrap().into_text().unwrap();
    let PairControl::RevealPk { pk: init_pk_hex } = serde_json::from_str(&reveal_init_txt).unwrap()
    else {
        panic!("expected RevealPk");
    };
    assert_eq!(init_pk_hex, hex::encode(init_pk.as_bytes()));
    let shared_init = init_sec
        .diffie_hellman(&PublicKey::from(join_pk_bytes))
        .to_bytes();
    let shared_join = join_sec.diffie_hellman(&init_pk).to_bytes();

    assert_eq!(
        compute_sas(&shared_init, init_pk.as_bytes(), &join_pk_bytes),
        compute_sas(&shared_join, &join_pk_bytes, init_pk.as_bytes())
    );

    let pair_key_init = derive_pairing_key(&shared_init, init_pk.as_bytes(), &join_pk_bytes);
    let nonce = random_nonce();
    let ct = encrypt_aead(
        &pair_key_init,
        b"clipsync/v1/key-transfer",
        &nonce,
        &master_key.0,
    )
    .unwrap();

    init_ws
        .send(Message::Text(
            serde_json::to_string(&PairControl::KeyTransfer {
                nonce: hex::encode(nonce),
                ciphertext: hex::encode(ct),
            })
            .unwrap()
            .into(),
        ))
        .await
        .unwrap();

    let kt_txt = join_ws.next().await.unwrap().unwrap().into_text().unwrap();
    let PairControl::KeyTransfer { nonce, ciphertext } = serde_json::from_str(&kt_txt).unwrap()
    else {
        panic!("expected KeyTransfer");
    };
    let pair_key_join = derive_pairing_key(&shared_join, &join_pk_bytes, init_pk.as_bytes());
    let dec = decrypt_aead(
        &pair_key_join,
        b"clipsync/v1/key-transfer",
        &hex::decode(nonce).unwrap().try_into().unwrap(),
        &hex::decode(ciphertext).unwrap(),
    )
    .unwrap();
    assert_eq!(dec, master_key.0);
}

async fn spawn_relay_with_proxies(
    trusted_proxies: Vec<clipsync_relay::config::TrustedProxy>,
) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let cfg = RelayConfig {
        trusted_proxies,
        ..Default::default()
    };
    let state = RelayState::new(cfg);
    let app = build_router(state);
    tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
        .unwrap();
    });
    addr
}

async fn attempt_wrong_pair(
    addr: SocketAddr,
    header_name: Option<&str>,
    header_val: Option<&str>,
) -> bool {
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    let mut req = format!("ws://{addr}/pair").into_client_request().unwrap();
    if let (Some(k), Some(v)) = (header_name, header_val) {
        req.headers_mut().insert(
            tokio_tungstenite::tungstenite::http::header::HeaderName::from_bytes(k.as_bytes())
                .unwrap(),
            v.parse().unwrap(),
        );
    }
    let Ok((mut ws, _)) = connect_async(req).await else {
        return false; // rejected (e.g. 429)
    };
    let join = serde_json::to_string(&PairControl::JoinSession {
        code: "ZZZZZZ".into(),
        pk_commit: "00".repeat(32),
        device_name: "attacker".into(),
    })
    .unwrap();
    let _ = ws.send(Message::Text(join.into())).await;
    let _ = ws.next().await;
    true
}

#[tokio::test]
async fn test_untrusted_peer_cannot_bypass_rate_limit_with_x_real_ip() {
    let addr = spawn_relay_with_proxies(vec![]).await;
    let mut accepted = 0;
    for i in 0..30 {
        let fake_ip = format!("203.0.113.{}", i + 1);
        if attempt_wrong_pair(addr, Some("x-real-ip"), Some(&fake_ip)).await {
            accepted += 1;
        }
    }
    assert_eq!(
        accepted, 10,
        "untrusted peer must be rate-limited after 10 failures despite rotating X-Real-IP"
    );
}

#[tokio::test]
async fn test_untrusted_peer_cannot_bypass_rate_limit_with_x_forwarded_for() {
    let addr = spawn_relay_with_proxies(vec![]).await;
    let mut accepted = 0;
    for i in 0..30 {
        let fake_ip = format!("198.51.100.{}", i + 1);
        if attempt_wrong_pair(addr, Some("x-forwarded-for"), Some(&fake_ip)).await {
            accepted += 1;
        }
    }
    assert_eq!(
        accepted, 10,
        "untrusted peer must be rate-limited after 10 failures despite rotating X-Forwarded-For"
    );
}

#[tokio::test]
async fn test_trusted_proxy_gives_separate_counters_per_forwarded_client() {
    let proxy: clipsync_relay::config::TrustedProxy = "127.0.0.1/32".parse().unwrap();
    let addr = spawn_relay_with_proxies(vec![proxy]).await;
    // Exhaust client A (10 failures)
    for _ in 0..10 {
        assert!(
            attempt_wrong_pair(
                addr,
                Some("x-forwarded-for"),
                Some("198.51.100.1, 127.0.0.1")
            )
            .await
        );
    }
    // Client A's 11th attempt must be blocked
    assert!(
        !attempt_wrong_pair(
            addr,
            Some("x-forwarded-for"),
            Some("198.51.100.1, 127.0.0.1")
        )
        .await
    );
    // Client B must still be allowed (separate counter)
    assert!(
        attempt_wrong_pair(
            addr,
            Some("x-forwarded-for"),
            Some("198.51.100.2, 127.0.0.1")
        )
        .await
    );
}
