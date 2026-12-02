use std::path::PathBuf;

use clipsync_proto::{
    compress_if_needed, compute_sas, decrypt_aead, derive_pairing_key, encrypt_aead, open_clip,
    seal_clip, sha256_hex, sign_auth_challenge, verify_auth_challenge, ClipDeduplicator,
    ClipFormat, ForwardFrame, InnerMeta, MasterKey, PairingUri, PayloadCompression,
    FRAME_KIND_CLIP, GZIP_THRESHOLD_BYTES, PROTOCOL_VERSION,
};
use serde::{Deserialize, Serialize};
use x25519_dalek::{PublicKey, StaticSecret};

#[derive(Serialize, Deserialize)]
struct TestVectors {
    master_key_hex: String,
    room_pk_hex: String,
    room_id_hex: String,
    clip_enc_key_hex: String,
    lan_token_hex: String,
    auth_nonce_hex: String,
    device_id_hex: String,
    auth_sig_hex: String,
    ecdh_secret_a_hex: String,
    ecdh_secret_b_hex: String,
    ecdh_pk_a_hex: String,
    ecdh_pk_b_hex: String,
    ecdh_shared_hex: String,
    sas_code: String,
    pairing_key_hex: String,
    frame_nonce_hex: String,
    sample_text: String,
    sealed_frame_hex: String,
}

#[test]
fn test_key_derivation_and_auth_challenge() {
    let mk = MasterKey([0x42; 32]);
    let keys = mk.derive_keys();
    let nonce = [0x11; 32];
    let device_id = [0x22; 16];

    let sig = sign_auth_challenge(&keys.signing_key, &nonce, &device_id);
    verify_auth_challenge(&keys.room_pk, &nonce, &device_id, &sig).expect("valid signature");

    let mut bad_nonce = nonce;
    bad_nonce[0] ^= 0xff;
    assert!(verify_auth_challenge(&keys.room_pk, &bad_nonce, &device_id, &sig).is_err());
}

#[test]
fn test_seal_open_and_tamper_detection() {
    let mk = MasterKey::generate();
    let keys = mk.derive_keys();
    let sender_id = [0x01; 16];
    let body = b"hello clipsync world!";

    let (compression, wire_body) = compress_if_needed(ClipFormat::Text, body).unwrap();
    assert_eq!(compression, PayloadCompression::None);

    let meta = InnerMeta {
        msg_id: "0193a8b2-0000-7000-8000-000000000001".into(),
        device_id: hex::encode(sender_id),
        device_name: "linux-test".into(),
        epoch: 100,
        seq: 1,
        format: ClipFormat::Text,
        mime: "text/plain;charset=utf-8".into(),
        compression,
        sha256: sha256_hex(body),
        ts_ms: 1_700_000_000_000,
    };

    let frame = seal_clip(
        &keys.clip_enc_key,
        keys.room_id,
        sender_id,
        &meta,
        &wire_body,
    )
    .unwrap();
    let encoded = frame.encode().unwrap();
    let decoded = ForwardFrame::decode(&encoded).unwrap();

    let (dec_meta, dec_body) = open_clip(&keys.clip_enc_key, &decoded).unwrap();
    assert_eq!(dec_meta, meta);
    assert_eq!(dec_body, body);

    // Tamper with sender_id in header -> AAD mismatch must fail
    let mut tampered = decoded.clone();
    tampered.sender_id[0] ^= 0x01;
    assert!(open_clip(&keys.clip_enc_key, &tampered).is_err());
}

#[test]
fn test_gzip_compression_for_large_text() {
    let large = "ClipSync repeatable text line.\n".repeat(1000);
    assert!(large.len() > GZIP_THRESHOLD_BYTES);

    let (compression, wire_body) = compress_if_needed(ClipFormat::Text, large.as_bytes()).unwrap();
    assert_eq!(compression, PayloadCompression::Gzip);
    assert!(wire_body.len() < large.len() / 2);

    let mk = MasterKey::generate();
    let keys = mk.derive_keys();
    let sender_id = [0x09; 16];
    let meta = InnerMeta {
        msg_id: "msg-gzip".into(),
        device_id: hex::encode(sender_id),
        device_name: "linux".into(),
        epoch: 1,
        seq: 1,
        format: ClipFormat::Text,
        mime: "text/plain;charset=utf-8".into(),
        compression,
        sha256: sha256_hex(large.as_bytes()),
        ts_ms: 1_700_000_000_000,
    };
    let frame = seal_clip(
        &keys.clip_enc_key,
        keys.room_id,
        sender_id,
        &meta,
        &wire_body,
    )
    .unwrap();
    let (_, out) = open_clip(&keys.clip_enc_key, &frame).unwrap();
    assert_eq!(out, large.as_bytes());
}

#[test]
fn test_dedup_and_echo_loop_prevention() {
    let mut dedup = ClipDeduplicator::new();
    let h1 = sha256_hex(b"abc");

    assert!(dedup.should_send(&h1));
    dedup.record_sent(h1.clone());
    assert!(!dedup.should_send(&h1));

    // Incoming clip from peer
    let h2 = sha256_hex(b"from-android");
    assert!(dedup.should_apply("m1", "android", 1, 1, &h2));
    dedup.record_applied("m1".into(), "android".into(), 1, 1, h2.clone());

    // Echo-loop check: local clipboard now has h2, must NOT re-send
    assert!(!dedup.should_send(&h2));
    // Replay of same msg_id or older seq must be rejected
    assert!(!dedup.should_apply("m1", "android", 1, 1, &h2));
    assert!(!dedup.should_apply("m2", "android", 1, 1, &sha256_hex(b"other")));
    assert!(dedup.should_apply("m3", "android", 1, 2, &sha256_hex(b"newer")));
}

#[test]
fn test_pairing_uri_roundtrip() {
    let mk = MasterKey::generate();
    let uri = PairingUri {
        master_key: mk.clone(),
        relay_url: "wss://relay.example.com/ws".into(),
        device_name: "My Linux Desktop".into(),
        lan_addr: Some("192.168.1.10:8765".into()),
        cert_fp: Some("0123456789abcdef".into()),
    };
    let encoded = uri.to_uri();
    let parsed = PairingUri::from_uri(&encoded).unwrap();
    assert_eq!(parsed.master_key.0, mk.0);
    assert_eq!(parsed.relay_url, "wss://relay.example.com/ws");
    assert_eq!(parsed.device_name, "My Linux Desktop");
    assert_eq!(parsed.lan_addr.as_deref(), Some("192.168.1.10:8765"));
    assert_eq!(parsed.cert_fp.as_deref(), Some("0123456789abcdef"));
}

#[test]
fn test_sas_symmetry_and_generate_cross_platform_vectors() {
    let mk = MasterKey([
        0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0x0c, 0x0d, 0x0e,
        0x0f, 0x10, 0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x17, 0x18, 0x19, 0x1a, 0x1b, 0x1c, 0x1d,
        0x1e, 0x1f,
    ]);
    let keys = mk.derive_keys();
    let auth_nonce = [0xaa; 32];
    let device_id = [0xbb; 16];
    let sig = sign_auth_challenge(&keys.signing_key, &auth_nonce, &device_id);

    let sec_a_bytes = [0x31; 32];
    let sec_b_bytes = [0x57; 32];
    let sec_a = StaticSecret::from(sec_a_bytes);
    let sec_b = StaticSecret::from(sec_b_bytes);
    let pk_a = PublicKey::from(&sec_a);
    let pk_b = PublicKey::from(&sec_b);

    let shared_a = sec_a.diffie_hellman(&pk_b).to_bytes();
    let shared_b = sec_b.diffie_hellman(&pk_a).to_bytes();
    assert_eq!(shared_a, shared_b);

    let sas_ab = compute_sas(&shared_a, pk_a.as_bytes(), pk_b.as_bytes());
    let sas_ba = compute_sas(&shared_b, pk_b.as_bytes(), pk_a.as_bytes());
    assert_eq!(sas_ab, sas_ba);
    assert_eq!(sas_ab.len(), 6);

    let pair_key_ab = derive_pairing_key(&shared_a, pk_a.as_bytes(), pk_b.as_bytes());
    let pair_key_ba = derive_pairing_key(&shared_b, pk_b.as_bytes(), pk_a.as_bytes());
    assert_eq!(pair_key_ab, pair_key_ba);

    // Deterministic sealed frame
    let sample_text = "Cross-platform ClipSync vector test!".to_string();
    let frame_nonce = [0x77; 12];
    let meta = InnerMeta {
        msg_id: "0193a8b2-0000-7000-8000-000000000099".into(),
        device_id: hex::encode(device_id),
        device_name: "vector-linux".into(),
        epoch: 1,
        seq: 1,
        format: ClipFormat::Text,
        mime: "text/plain;charset=utf-8".into(),
        compression: PayloadCompression::None,
        sha256: sha256_hex(sample_text.as_bytes()),
        ts_ms: 1_700_000_000_000,
    };
    let inner = clipsync_proto::encode_inner_payload(&meta, sample_text.as_bytes()).unwrap();
    let mut frame = ForwardFrame {
        version: PROTOCOL_VERSION,
        kind: FRAME_KIND_CLIP,
        room_id: keys.room_id,
        sender_id: device_id,
        nonce: frame_nonce,
        ciphertext: Vec::new(),
    };
    let aad = frame.aad();
    frame.ciphertext = encrypt_aead(&keys.clip_enc_key, &aad, &frame_nonce, &inner).unwrap();
    let dec = decrypt_aead(&keys.clip_enc_key, &aad, &frame_nonce, &frame.ciphertext).unwrap();
    assert_eq!(dec, inner);

    let vectors = TestVectors {
        master_key_hex: hex::encode(mk.0),
        room_pk_hex: hex::encode(keys.room_pk),
        room_id_hex: hex::encode(keys.room_id),
        clip_enc_key_hex: hex::encode(keys.clip_enc_key),
        lan_token_hex: hex::encode(keys.lan_token),
        auth_nonce_hex: hex::encode(auth_nonce),
        device_id_hex: hex::encode(device_id),
        auth_sig_hex: hex::encode(sig),
        ecdh_secret_a_hex: hex::encode(sec_a_bytes),
        ecdh_secret_b_hex: hex::encode(sec_b_bytes),
        ecdh_pk_a_hex: hex::encode(pk_a.as_bytes()),
        ecdh_pk_b_hex: hex::encode(pk_b.as_bytes()),
        ecdh_shared_hex: hex::encode(shared_a),
        sas_code: sas_ab,
        pairing_key_hex: hex::encode(pair_key_ab),
        frame_nonce_hex: hex::encode(frame_nonce),
        sample_text,
        sealed_frame_hex: hex::encode(frame.encode().unwrap()),
    };

    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let docs_dir = manifest_dir.join("../../docs");
    std::fs::create_dir_all(&docs_dir).unwrap();
    let json = serde_json::to_string_pretty(&vectors).unwrap();
    std::fs::write(docs_dir.join("protocol-test-vectors.json"), json).unwrap();
}
