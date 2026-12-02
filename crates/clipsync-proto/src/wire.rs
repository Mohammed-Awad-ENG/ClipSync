use std::io::{Read, Write};

use flate2::{read::GzDecoder, write::GzEncoder, Compression as FlateLevel};
use serde::{Deserialize, Serialize};

use crate::{
    crypto::{decrypt_aead, encrypt_aead, random_nonce, sha256_hex},
    error::ProtoError,
};

pub const PROTOCOL_VERSION: u8 = 1;
pub const FRAME_KIND_CLIP: u8 = 0x10;
pub const FORWARD_HEADER_LEN: usize = 1 + 1 + 32 + 16 + 12; // 62 bytes
pub const MAX_FRAME_BYTES: usize = 8 * 1024 * 1024 + 65_536;
pub const MAX_UNCOMPRESSED_TEXT_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_DECOMPRESSED_BYTES: usize = 8 * 1024 * 1024;
pub const GZIP_THRESHOLD_BYTES: usize = 16 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum OuterControl {
    AuthChallenge {
        nonce: String,
        server_ts_ms: u64,
    },
    AuthResponse {
        room_id: String,
        room_pk: String,
        device_id: String,
        sig: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        device_pk: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        device_sig: Option<String>,
    },
    AuthOk {
        peer_count: usize,
    },
    AuthErr {
        code: String,
        message: String,
    },
    Ping {
        ts_ms: u64,
    },
    Pong {
        ts_ms: u64,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum PairControl {
    CreateSession {
        pk_commit: String,
        device_name: String,
    },
    SessionCreated {
        code: String,
        expires_in_secs: u64,
    },
    JoinSession {
        code: String,
        pk_commit: String,
        device_name: String,
    },
    PeerJoined {
        pk_commit: String,
        device_name: String,
    },
    RevealPk {
        pk: String,
    },
    KeyTransfer {
        nonce: String,
        ciphertext: String,
    },
    PairComplete,
    PairError {
        code: String,
        message: String,
    },
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ClipFormat {
    Text,
    Image,
    LanInfo,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PayloadCompression {
    None,
    Gzip,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct InnerMeta {
    pub msg_id: String,
    pub device_id: String,
    pub device_name: String,
    pub epoch: u64,
    pub seq: u64,
    pub format: ClipFormat,
    pub mime: String,
    pub compression: PayloadCompression,
    pub sha256: String,
    pub ts_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LanPeerInfo {
    pub addrs: Vec<String>,
    pub port: u16,
    pub cert_sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForwardFrame {
    pub version: u8,
    pub kind: u8,
    pub room_id: [u8; 32],
    pub sender_id: [u8; 16],
    pub nonce: [u8; 12],
    pub ciphertext: Vec<u8>,
}

impl ForwardFrame {
    pub fn aad(&self) -> [u8; FORWARD_HEADER_LEN] {
        let mut aad = [0u8; FORWARD_HEADER_LEN];
        aad[0] = self.version;
        aad[1] = self.kind;
        aad[2..34].copy_from_slice(&self.room_id);
        aad[34..50].copy_from_slice(&self.sender_id);
        aad[50..62].copy_from_slice(&self.nonce);
        aad
    }

    pub fn encode(&self) -> Result<Vec<u8>, ProtoError> {
        let total = FORWARD_HEADER_LEN + self.ciphertext.len();
        if total > MAX_FRAME_BYTES {
            return Err(ProtoError::FrameTooLarge(total));
        }
        let mut out = Vec::with_capacity(total);
        out.extend_from_slice(&self.aad());
        out.extend_from_slice(&self.ciphertext);
        Ok(out)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, ProtoError> {
        if bytes.len() > MAX_FRAME_BYTES {
            return Err(ProtoError::FrameTooLarge(bytes.len()));
        }
        if bytes.len() < FORWARD_HEADER_LEN + 16 {
            return Err(ProtoError::FrameTooShort(bytes.len()));
        }
        let version = bytes[0];
        if version != PROTOCOL_VERSION {
            return Err(ProtoError::UnsupportedVersion(version));
        }
        let kind = bytes[1];
        if kind != FRAME_KIND_CLIP {
            return Err(ProtoError::UnexpectedFrameKind(kind));
        }
        let mut room_id = [0u8; 32];
        room_id.copy_from_slice(&bytes[2..34]);
        let mut sender_id = [0u8; 16];
        sender_id.copy_from_slice(&bytes[34..50]);
        let mut nonce = [0u8; 12];
        nonce.copy_from_slice(&bytes[50..62]);

        Ok(Self {
            version,
            kind,
            room_id,
            sender_id,
            nonce,
            ciphertext: bytes[62..].to_vec(),
        })
    }
}

pub fn encode_inner_payload(meta: &InnerMeta, body: &[u8]) -> Result<Vec<u8>, ProtoError> {
    let meta_bytes = serde_json::to_vec(meta)?;
    let meta_len =
        u32::try_from(meta_bytes.len()).map_err(|_| ProtoError::FrameTooLarge(meta_bytes.len()))?;

    let mut out = Vec::with_capacity(4 + meta_bytes.len() + body.len());
    out.extend_from_slice(&meta_len.to_be_bytes());
    out.extend_from_slice(&meta_bytes);
    out.extend_from_slice(body);
    Ok(out)
}

pub fn decode_inner_payload(raw: &[u8]) -> Result<(InnerMeta, &[u8]), ProtoError> {
    if raw.len() < 4 {
        return Err(ProtoError::FrameTooShort(raw.len()));
    }
    let meta_len = u32::from_be_bytes([raw[0], raw[1], raw[2], raw[3]]) as usize;
    if raw.len() < 4 + meta_len {
        return Err(ProtoError::FrameTooShort(raw.len()));
    }
    let meta: InnerMeta = serde_json::from_slice(&raw[4..4 + meta_len])?;
    Ok((meta, &raw[4 + meta_len..]))
}

pub fn compress_if_needed(
    format: ClipFormat,
    raw_body: &[u8],
) -> Result<(PayloadCompression, Vec<u8>), ProtoError> {
    if format == ClipFormat::Text && raw_body.len() > GZIP_THRESHOLD_BYTES {
        let mut encoder = GzEncoder::new(Vec::new(), FlateLevel::fast());
        encoder.write_all(raw_body)?;
        let compressed = encoder.finish()?;
        if compressed.len() < raw_body.len() {
            return Ok((PayloadCompression::Gzip, compressed));
        }
    }
    Ok((PayloadCompression::None, raw_body.to_vec()))
}

pub fn decompress_if_needed(
    compression: PayloadCompression,
    body: &[u8],
) -> Result<Vec<u8>, ProtoError> {
    match compression {
        PayloadCompression::None => {
            if body.len() > MAX_DECOMPRESSED_BYTES {
                return Err(ProtoError::FrameTooLarge(body.len()));
            }
            Ok(body.to_vec())
        }
        PayloadCompression::Gzip => {
            let decoder = GzDecoder::new(body);
            let mut limited = decoder.take((MAX_DECOMPRESSED_BYTES + 1) as u64);
            let mut out = Vec::new();
            limited.read_to_end(&mut out)?;
            if out.len() > MAX_DECOMPRESSED_BYTES {
                return Err(ProtoError::FrameTooLarge(out.len()));
            }
            Ok(out)
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn seal_clip(
    enc_key: &[u8; 32],
    room_id: [u8; 32],
    sender_id: [u8; 16],
    meta: &InnerMeta,
    wire_body: &[u8],
) -> Result<ForwardFrame, ProtoError> {
    let plaintext = encode_inner_payload(meta, wire_body)?;
    let nonce = random_nonce();
    let mut frame = ForwardFrame {
        version: PROTOCOL_VERSION,
        kind: FRAME_KIND_CLIP,
        room_id,
        sender_id,
        nonce,
        ciphertext: Vec::new(),
    };
    let aad = frame.aad();
    frame.ciphertext = encrypt_aead(enc_key, &aad, &nonce, &plaintext)?;
    Ok(frame)
}

pub fn open_clip(
    enc_key: &[u8; 32],
    frame: &ForwardFrame,
) -> Result<(InnerMeta, Vec<u8>), ProtoError> {
    let aad = frame.aad();
    let plaintext = decrypt_aead(enc_key, &aad, &frame.nonce, &frame.ciphertext)?;
    let (meta, wire_body) = decode_inner_payload(&plaintext)?;
    let raw_body = decompress_if_needed(meta.compression, wire_body)?;
    let actual_hash = sha256_hex(&raw_body);
    if actual_hash != meta.sha256 {
        return Err(ProtoError::HashMismatch {
            expected: meta.sha256,
            got: actual_hash,
        });
    }
    Ok((meta, raw_body))
}
