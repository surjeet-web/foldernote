//! Offline Ed25519 license verification for FolderNote.
//!
//! Only serials `1..=2000` signed by the one-time offline private key verify.
//! Replace `EMBEDDED_PUBKEY` with the output of `mint_once` before release.

use base32::RFC4648;
use ed25519_dalek::{Signature, Verifier, VerifyingKey};
use thiserror::Error;

pub const MAX_LICENSES: u16 = 2_000;
pub const DOMAIN_TAG: &[u8] = b"FOLDERNOTE-V1-OFFLINE-LICENSE:";

/// Generated once by the offline `mint_once` run (mint_output/embedded_pubkey_bytes.rs).
pub const EMBEDDED_PUBKEY: [u8; 32] = [
    252, 143, 197, 239, 76, 74, 143, 158, 116, 180, 88, 22, 249, 134, 130, 255, 202, 109, 143, 153,
    121, 255, 66, 26, 102, 75, 0, 175, 157, 126, 173, 243,
];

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
    let b32 = RFC4648.encode(&raw);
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
    let raw = RFC4648
        .decode(payload_b32)
        .map_err(|_| LicenseError::Format)?;
    if raw.len() != 72 {
        return Err(LicenseError::Format);
    }
    let mut nonce = [0u8; 8];
    nonce.copy_from_slice(&raw[..8]);
    let sig_bytes: [u8; 64] = raw[8..72].try_into().map_err(|_| LicenseError::Format)?;
    let sig = Signature::from_bytes(&sig_bytes);
    let vk =
        VerifyingKey::from_bytes(embedded_pubkey_bytes).map_err(|_| LicenseError::PublicKey)?;
    vk.verify(&license_message(serial, nonce), &sig)
        .map_err(|_| LicenseError::Signature)?;
    Ok(VerifiedLicense { serial })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    fn test_key() -> (SigningKey, [u8; 32]) {
        let signing = SigningKey::from_bytes(&[7u8; 32]);
        let pubkey = signing.verifying_key().to_bytes();
        (signing, pubkey)
    }

    #[test]
    fn valid_signature_verifies_and_returns_serial() {
        let (signing, pubkey) = test_key();
        let nonce = [1, 2, 3, 4, 5, 6, 7, 8];
        let sig = signing.sign(&license_message(42, nonce));
        let key = encode_key(42, nonce, &sig);
        assert!(key.starts_with("FN-0042-"));
        let verified = verify_key_offline(&key, &pubkey).unwrap();
        assert_eq!(verified.serial, 42);
        // Case-insensitive and whitespace tolerant on input.
        assert!(verify_key_offline(&format!("  {}  ", key.to_lowercase()), &pubkey).is_ok());
    }

    #[test]
    fn tampered_serial_or_signature_is_rejected() {
        let (signing, pubkey) = test_key();
        let nonce = [9u8; 8];
        let sig = signing.sign(&license_message(1, nonce));
        let key = encode_key(1, nonce, &sig);
        let tampered = key.replacen("FN-0001-", "FN-0002-", 1);
        assert!(matches!(
            verify_key_offline(&tampered, &pubkey),
            Err(LicenseError::Signature)
        ));
        let mut env = key.clone().into_bytes();
        let last = env.len() - 3;
        env[last] = if env[last] == b'A' { b'B' } else { b'A' };
        let mutated = String::from_utf8(env).unwrap();
        assert!(verify_key_offline(&mutated, &pubkey).is_err());
    }

    #[test]
    fn malformed_and_out_of_range_keys_fail() {
        let (_, pubkey) = test_key();
        for bad in ["", "FN", "FN-0001", "FN-0001-!!!!", "XX-0001-AAAA"] {
            assert!(
                verify_key_offline(bad, &pubkey).is_err(),
                "accepted {bad:?}"
            );
        }
        let (signing, pubkey) = test_key();
        let sig = signing.sign(&license_message(1, [0u8; 8]));
        let key = encode_key(1, [0u8; 8], &sig).replacen("FN-0001-", "FN-2001-", 1);
        assert!(matches!(
            verify_key_offline(&key, &pubkey),
            Err(LicenseError::SerialOutOfRange(2001))
        ));
        // Embedded production key does not validate a test-key signature.
        assert!(verify_key_offline(&encode_key(1, [0u8; 8], &sig), &EMBEDDED_PUBKEY).is_err());
    }
}
