use thiserror::Error;

#[derive(Debug, Error)]
pub enum ProtoError {
    #[error("invalid key length: expected {expected}, got {got}")]
    InvalidKeyLength { expected: usize, got: usize },

    #[error("unsupported protocol version: {0}")]
    UnsupportedVersion(u8),

    #[error("unexpected frame kind: {0:#x}")]
    UnexpectedFrameKind(u8),

    #[error("frame too short: {0} bytes")]
    FrameTooShort(usize),

    #[error("frame exceeds maximum allowed size ({0} bytes)")]
    FrameTooLarge(usize),

    #[error("cryptographic operation failed")]
    CryptoFailure,

    #[error("signature verification failed")]
    InvalidSignature,

    #[error("json serialization error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("compression/decompression error: {0}")]
    Io(#[from] std::io::Error),

    #[error("hex decode error: {0}")]
    Hex(#[from] hex::FromHexError),

    #[error("invalid pairing uri: {0}")]
    InvalidPairingUri(String),

    #[error("hash mismatch: expected {expected}, got {got}")]
    HashMismatch { expected: String, got: String },
}
