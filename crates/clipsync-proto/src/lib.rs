pub mod crypto;
pub mod dedup;
pub mod error;
pub mod pairing_uri;
pub mod wire;

pub use crypto::{
    compute_sas, decrypt_aead, derive_device_id, derive_pairing_key, device_pk_from_seed,
    encrypt_aead, random_nonce, sha256_hex, sign_auth_challenge, sign_device_auth,
    sign_device_auth_from_seed, verify_auth_challenge, verify_device_auth, DerivedKeys, MasterKey,
};
pub use dedup::ClipDeduplicator;
pub use error::ProtoError;
pub use pairing_uri::PairingUri;
pub use wire::{
    compress_if_needed, decode_inner_payload, decompress_if_needed, encode_inner_payload,
    open_clip, seal_clip, ClipFormat, ForwardFrame, InnerMeta, LanPeerInfo, OuterControl,
    PairControl, PayloadCompression, FRAME_KIND_CLIP, GZIP_THRESHOLD_BYTES, MAX_FRAME_BYTES,
    MAX_UNCOMPRESSED_TEXT_BYTES, PROTOCOL_VERSION,
};
