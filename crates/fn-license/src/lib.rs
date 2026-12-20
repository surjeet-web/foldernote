//! Offline Ed25519 license verification for FolderNote.
//!
//! Only serials `1..=2000` signed by the one-time offline private key verify.
//! Replace `EMBEDDED_PUBKEY` with the output of `mint_once` before release.

use base32::Alphabet;
use ed25519_dalek::{Signature, Verifier, VerifyingKey};
use thiserror::Error;

pub const MAX_LICENSES: u16 = 2_000;
pub const DOMAIN_TAG: &[u8] = b"FOLDERNOTE-V1-OFFLINE-LICENSE:";

/// Generated once by the offline `mint_once` run (mint_output/embedded_pubkey_bytes.rs).
pub const EMBEDDED_PUBKEY: [u8; 32] = [252, 143, 197, 239, 76, 74, 143, 158, 116, 180, 88, 22, 249, 134, 130, 255, 202, 109, 143, 153, 121, 255, 66, 26, 102, 75, 0, 175, 157, 126, 173, 243];

#[derive(Debug, Error)]
pub enum LicenseError {
    #[error("invalid key format")]
    Format,
    #[error("serial {0} outside allowed range 1..={MAX_LICENSES}")]
    SerialOutOfRange(u16),
    #[error("invalid embedded public key")]
    PublicKey,
    #[error("invalid cryptographic signature")]
    Signature,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedLicense {
    pub serial: u16,
}

pub fn license_message(serial: u16, nonce: [u8; 8]) -> Vec<u8> {
    let mut msg = Vec::with_capacity(DOMAIN_TAG.len() + 10);
    msg.extend_from_slice(DOMAIN_TAG);
    msg.extend_from_slice(&serial.to_be_bytes());
    msg.extend_from_slice(&nonce);
    msg
}

pub fn encode_key(serial: u16, nonce: [u8; 8], sig: &Signature) -> String {
    let mut raw = Vec::with_capacity(72);
    raw.extend_from_slice(&nonce);
    raw.extend_from_slice(&sig.to_bytes());
    let b32 = base32::encode(Alphabet::Rfc4648 { padding: false }, &raw);
    format!("FN-{serial:04}-{b32}")
}

pub fn verify_key_offline(
    key_str: &str,
    embedded_pubkey_bytes: &[u8; 32],
) -> Result<VerifiedLicense, LicenseError> {
    let trimmed = key_str.trim().to_uppercase();
    let mut parts = trimmed.splitn(3, '-');
    if parts.next() != Some("FN") {
        return Err(LicenseError::Format);
    }
    let serial: u16 = parts
        .next()
        .ok_or(LicenseError::Format)?
        .parse()
        .map_err(|_| LicenseError::Format)?;
    if !(1..=MAX_LICENSES).contains(&serial) {
        return Err(LicenseError::SerialOutOfRange(serial));
    }
    let payload_b32 = parts.next().ok_or(LicenseError::Format)?;
    let raw = base32::decode(Alphabet::Rfc4648 { padding: false }, payload_b32)
        .ok_or(LicenseError::Format)?;
    if raw.len() != 72 {
        return Err(LicenseError::Format);
    }
    let mut nonce = [0u8; 8];
    nonce.copy_from_slice(&raw[..8]);
    let sig_bytes: [u8; 64] = raw[8..72].try_into().map_err(|_| LicenseError::Format)?;
    let sig = Signature::from_bytes(&sig_bytes);
    let vk = VerifyingKey::from_bytes(embedded_pubkey_bytes).map_err(|_| LicenseError::PublicKey)?;
    vk.verify(&license_message(serial, nonce), &sig)
        .map_err(|_| LicenseError::Signature)?;
    Ok(VerifiedLicense { serial })
}
