use aes_gcm::{
    aead::{Aead, KeyInit, Payload},
    Aes256Gcm, Nonce,
};
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use hkdf::Hkdf;
use rand::RngCore;
use sha2::{Digest, Sha256};
use zeroize::{Zeroize, ZeroizeOnDrop};

use crate::error::ProtoError;

const INFO_ROOM_ED25519: &[u8] = b"clipsync/v1/room-ed25519";
const INFO_CLIP_ENC: &[u8] = b"clipsync/v1/clip-aes-256-gcm";
const INFO_LAN_TOKEN: &[u8] = b"clipsync/v1/lan-token";
const INFO_SAS: &[u8] = b"clipsync/v1/sas";
const INFO_PAIR_KEY: &[u8] = b"clipsync/v1/pair-key";
const AUTH_DOMAIN: &[u8] = b"clipsync/v1/auth";
const DEVICE_ID_DOMAIN: &[u8] = b"clipsync/v1/device-id";
const DEVICE_AUTH_DOMAIN: &[u8] = b"clipsync/v1/device-auth";

#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct MasterKey(pub [u8; 32]);

impl MasterKey {
    pub fn generate() -> Self {
        let mut bytes = [0u8; 32];
        rand::thread_rng().fill_bytes(&mut bytes);
        Self(bytes)
    }

    pub fn from_slice(slice: &[u8]) -> Result<Self, ProtoError> {
        if slice.len() != 32 {
            return Err(ProtoError::InvalidKeyLength {
                expected: 32,
                got: slice.len(),
            });
        }
        let mut bytes = [0u8; 32];
        bytes.copy_from_slice(slice);
        Ok(Self(bytes))
    }

    pub fn derive_keys(&self) -> DerivedKeys {
        let hk = Hkdf::<Sha256>::new(None, &self.0);

        let mut ed_seed = [0u8; 32];
        hk.expand(INFO_ROOM_ED25519, &mut ed_seed)
            .expect("32 bytes is valid HKDF length");

        let signing_key = SigningKey::from_bytes(&ed_seed);
        ed_seed.zeroize();

        let room_pk = signing_key.verifying_key().to_bytes();
        let room_id: [u8; 32] = Sha256::digest(room_pk).into();

        let mut clip_enc_key = [0u8; 32];
        hk.expand(INFO_CLIP_ENC, &mut clip_enc_key)
            .expect("32 bytes is valid HKDF length");

        let mut lan_token = [0u8; 32];
        hk.expand(INFO_LAN_TOKEN, &mut lan_token)
            .expect("32 bytes is valid HKDF length");

        DerivedKeys {
            signing_key,
            room_pk,
            room_id,
            clip_enc_key,
            lan_token,
        }
    }
}

#[derive(Clone)]
pub struct DerivedKeys {
    pub signing_key: SigningKey,
    pub room_pk: [u8; 32],
    pub room_id: [u8; 32],
    pub clip_enc_key: [u8; 32],
    pub lan_token: [u8; 32],
}

impl Drop for DerivedKeys {
    fn drop(&mut self) {
        self.clip_enc_key.zeroize();
        self.lan_token.zeroize();
    }
}

pub fn sign_auth_challenge(
    signing_key: &SigningKey,
    nonce: &[u8; 32],
    device_id: &[u8; 16],
) -> [u8; 64] {
    let mut msg = Vec::with_capacity(AUTH_DOMAIN.len() + 32 + 16);
    msg.extend_from_slice(AUTH_DOMAIN);
    msg.extend_from_slice(nonce);
    msg.extend_from_slice(device_id);
    signing_key.sign(&msg).to_bytes()
}

pub fn verify_auth_challenge(
    room_pk: &[u8; 32],
    nonce: &[u8; 32],
    device_id: &[u8; 16],
    sig_bytes: &[u8; 64],
) -> Result<(), ProtoError> {
    let verifying_key =
        VerifyingKey::from_bytes(room_pk).map_err(|_| ProtoError::InvalidSignature)?;
    let sig = Signature::from_bytes(sig_bytes);

    let mut msg = Vec::with_capacity(AUTH_DOMAIN.len() + 32 + 16);
    msg.extend_from_slice(AUTH_DOMAIN);
    msg.extend_from_slice(nonce);
    msg.extend_from_slice(device_id);

    verifying_key
        .verify(&msg, &sig)
        .map_err(|_| ProtoError::InvalidSignature)
}

pub fn device_pk_from_seed(seed: &[u8; 32]) -> [u8; 32] {
    SigningKey::from_bytes(seed).verifying_key().to_bytes()
}

pub fn sign_device_auth_from_seed(
    seed: &[u8; 32],
    nonce: &[u8; 32],
    room_id: &[u8; 32],
) -> [u8; 64] {
    let sk = SigningKey::from_bytes(seed);
    sign_device_auth(&sk, nonce, room_id)
}

pub fn derive_device_id(device_pk: &[u8; 32]) -> [u8; 16] {
    let mut h = Sha256::new();
    h.update(DEVICE_ID_DOMAIN);
    h.update(device_pk);
    let digest = h.finalize();
    let mut out = [0u8; 16];
    out.copy_from_slice(&digest[..16]);
    out
}

pub fn sign_device_auth(
    device_signing_key: &SigningKey,
    nonce: &[u8; 32],
    room_id: &[u8; 32],
) -> [u8; 64] {
    let mut msg = Vec::with_capacity(DEVICE_AUTH_DOMAIN.len() + 32 + 32);
    msg.extend_from_slice(DEVICE_AUTH_DOMAIN);
    msg.extend_from_slice(nonce);
    msg.extend_from_slice(room_id);
    device_signing_key.sign(&msg).to_bytes()
}

pub fn verify_device_auth(
    device_pk: &[u8; 32],
    nonce: &[u8; 32],
    room_id: &[u8; 32],
    sig_bytes: &[u8; 64],
) -> Result<(), ProtoError> {
    let verifying_key =
        VerifyingKey::from_bytes(device_pk).map_err(|_| ProtoError::InvalidSignature)?;
    let sig = Signature::from_bytes(sig_bytes);
    let mut msg = Vec::with_capacity(DEVICE_AUTH_DOMAIN.len() + 32 + 32);
    msg.extend_from_slice(DEVICE_AUTH_DOMAIN);
    msg.extend_from_slice(nonce);
    msg.extend_from_slice(room_id);
    verifying_key
        .verify(&msg, &sig)
        .map_err(|_| ProtoError::InvalidSignature)
}

pub fn encrypt_aead(
    key: &[u8; 32],
    aad: &[u8],
    nonce: &[u8; 12],
    plaintext: &[u8],
) -> Result<Vec<u8>, ProtoError> {
    let cipher = Aes256Gcm::new_from_slice(key).map_err(|_| ProtoError::CryptoFailure)?;
    cipher
        .encrypt(
            Nonce::from_slice(nonce),
            Payload {
                msg: plaintext,
                aad,
            },
        )
        .map_err(|_| ProtoError::CryptoFailure)
}

pub fn decrypt_aead(
    key: &[u8; 32],
    aad: &[u8],
    nonce: &[u8; 12],
    ciphertext: &[u8],
) -> Result<Vec<u8>, ProtoError> {
    let cipher = Aes256Gcm::new_from_slice(key).map_err(|_| ProtoError::CryptoFailure)?;
    cipher
        .decrypt(
            Nonce::from_slice(nonce),
            Payload {
                msg: ciphertext,
                aad,
            },
        )
        .map_err(|_| ProtoError::CryptoFailure)
}

pub fn random_nonce() -> [u8; 12] {
    let mut nonce = [0u8; 12];
    rand::thread_rng().fill_bytes(&mut nonce);
    nonce
}

fn ordered_pks<'a>(pk_a: &'a [u8; 32], pk_b: &'a [u8; 32]) -> (&'a [u8; 32], &'a [u8; 32]) {
    if pk_a <= pk_b {
        (pk_a, pk_b)
    } else {
        (pk_b, pk_a)
    }
}

pub fn compute_sas(shared_secret: &[u8; 32], pk_a: &[u8; 32], pk_b: &[u8; 32]) -> String {
    let (min_pk, max_pk) = ordered_pks(pk_a, pk_b);
    let hk = Hkdf::<Sha256>::new(None, shared_secret);
    let mut info = Vec::with_capacity(INFO_SAS.len() + 64);
    info.extend_from_slice(INFO_SAS);
    info.extend_from_slice(min_pk);
    info.extend_from_slice(max_pk);

    let mut out = [0u8; 4];
    hk.expand(&info, &mut out)
        .expect("4 bytes is valid HKDF length");
    let num = u32::from_be_bytes(out) % 1_000_000;
    format!("{num:06}")
}

pub fn derive_pairing_key(shared_secret: &[u8; 32], pk_a: &[u8; 32], pk_b: &[u8; 32]) -> [u8; 32] {
    let (min_pk, max_pk) = ordered_pks(pk_a, pk_b);
    let hk = Hkdf::<Sha256>::new(None, shared_secret);
    let mut info = Vec::with_capacity(INFO_PAIR_KEY.len() + 64);
    info.extend_from_slice(INFO_PAIR_KEY);
    info.extend_from_slice(min_pk);
    info.extend_from_slice(max_pk);

    let mut key = [0u8; 32];
    hk.expand(&info, &mut key)
        .expect("32 bytes is valid HKDF length");
    key
}

pub fn sha256_hex(data: &[u8]) -> String {
    hex::encode(Sha256::digest(data))
}
