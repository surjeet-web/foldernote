//! Phase 3 end-to-end encrypted change-file sync engine.
//!
//! Writes encrypted ChaCha20-Poly1305 change envelopes into a user-chosen sync
//! folder (iCloud Drive, OneDrive, Dropbox, or a NAS). No company server needed.
//!
//! Cryptographic invariants:
//! - A fresh 128-bit salt and a fresh 96-bit nonce are drawn from the OS CSPRNG
//!   for every envelope. Neither is ever derived from the passphrase or reused.
//! - The 256-bit data-encryption key is derived with Argon2id and held in a
//!   [`Zeroizing`] buffer so it is wiped when dropped.
//! - Files are written atomically (temp file in the destination directory +
//!   rename) so a crashed sync never leaves a half-written `.fnsync` file.
//! - The on-disk envelope (version 1) is byte-compatible with FolderNote 1.0.

use argon2::Argon2;
use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};
use fn_core::NoteRecord;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;
use thiserror::Error;
use zeroize::Zeroizing;

/// Maximum size of an encrypted change file we are willing to read (16 MiB).
pub const MAX_ENVELOPE_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Debug, Error)]
pub enum SyncError {
    #[error("crypto error")]
    Crypto,
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("serialization error: {0}")]
    Serde(#[from] serde_json::Error),
    #[error("key derivation failed")]
    Kdf,
    #[error("random number generator failed")]
    Rng,
    #[error("unsupported envelope version {0}")]
    UnsupportedVersion(u8),
    #[error("envelope too large")]
    TooLarge,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChangeRecord {
    pub device_id: String,
    pub updated_at: i64,
    pub folder_path: String,
    pub note: NoteRecord,
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EncryptedEnvelope {
    pub version: u8,
    pub salt: [u8; 16],
    pub nonce: [u8; 12],
    pub ciphertext: Vec<u8>,
}

/// Derives a 256-bit key with Argon2id (default parameters).
///
/// The caller receives the key wrapped in [`Zeroizing`], so it is scrubbed as
/// soon as it goes out of scope.
pub fn derive_key(passphrase: &str, salt: &[u8; 16]) -> Result<Zeroizing<[u8; 32]>, SyncError> {
    let mut key = Zeroizing::new([0u8; 32]);
    Argon2::default()
        .hash_password_into(passphrase.as_bytes(), salt, key.as_mut())
        .map_err(|_| SyncError::Kdf)?;
    Ok(key)
}

fn random_bytes<const N: usize>() -> Result<[u8; N], SyncError> {
    let mut out = [0u8; N];
    getrandom::fill(&mut out).map_err(|_| SyncError::Rng)?;
    Ok(out)
}

pub fn encrypt_bytes(plaintext: &[u8], passphrase: &str) -> Result<EncryptedEnvelope, SyncError> {
    let salt: [u8; 16] = random_bytes()?;
    let nonce_bytes: [u8; 12] = random_bytes()?;

    let key = derive_key(passphrase, &salt)?;
    let cipher = ChaCha20Poly1305::new(&Key::from(*key));
    let ciphertext = cipher
        .encrypt(&Nonce::from(nonce_bytes), plaintext)
        .map_err(|_| SyncError::Crypto)?;

    Ok(EncryptedEnvelope {
        version: 1,
        salt,
        nonce: nonce_bytes,
        ciphertext,
    })
}

pub fn decrypt_bytes(env: &EncryptedEnvelope, passphrase: &str) -> Result<Vec<u8>, SyncError> {
    if env.version != 1 {
        return Err(SyncError::UnsupportedVersion(env.version));
    }
    let key = derive_key(passphrase, &env.salt)?;
    let cipher = ChaCha20Poly1305::new(&Key::from(*key));
    cipher
        .decrypt(&Nonce::from(env.nonce), env.ciphertext.as_ref())
        .map_err(|_| SyncError::Crypto)
}

pub fn encrypt_change(
    record: &ChangeRecord,
    passphrase: &str,
) -> Result<EncryptedEnvelope, SyncError> {
    let plaintext = Zeroizing::new(serde_json::to_vec(record)?);
    encrypt_bytes(&plaintext, passphrase)
}

pub fn decrypt_change(
    env: &EncryptedEnvelope,
    passphrase: &str,
) -> Result<ChangeRecord, SyncError> {
    let plaintext = Zeroizing::new(decrypt_bytes(env, passphrase)?);
    Ok(serde_json::from_slice(&plaintext)?)
}

/// Writes an encrypted change file atomically into `sync_dir`.
pub fn write_change_file(
    sync_dir: &Path,
    record: &ChangeRecord,
    passphrase: &str,
) -> Result<std::path::PathBuf, SyncError> {
    fs::create_dir_all(sync_dir)?;
    let env = encrypt_change(record, passphrase)?;
    let filename = format!(
        "{}-{}-{}.fnsync",
        record.updated_at, record.device_id, record.note.folder_uid
    );
    let path = sync_dir.join(filename);
    let bytes = serde_json::to_vec(&env)?;
    write_atomic(&path, &bytes)?;
    Ok(path)
}

/// Reads and decrypts a `.fnsync` file, enforcing a hard size cap before parsing.
pub fn read_change_file(path: &Path, passphrase: &str) -> Result<ChangeRecord, SyncError> {
    let meta = fs::metadata(path)?;
    if meta.len() > MAX_ENVELOPE_BYTES {
        return Err(SyncError::TooLarge);
    }
    let bytes = fs::read(path)?;
    let env: EncryptedEnvelope = serde_json::from_slice(&bytes)?;
    decrypt_change(&env, passphrase)
}

/// Atomic write: temp file in the same directory, fsync, then rename over target.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), SyncError> {
    use std::io::Write;
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(dir)?;
    let mut tmp = tempfile::Builder::new()
        .prefix(".foldernote-tmp-")
        .tempfile_in(dir)?;
    tmp.write_all(bytes)?;
    tmp.as_file().sync_all()?;
    tmp.persist(path).map_err(|e| SyncError::Io(e.error))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_record() -> ChangeRecord {
        ChangeRecord {
            device_id: "dev-1".into(),
            updated_at: 1_700_000_000,
            folder_path: "/tmp/demo".into(),
            note: NoteRecord {
                folder_uid: "uid-1".into(),
                title: "Title".into(),
                summary: "Summary".into(),
                body_md: "body".into(),
                status: Some("Active".into()),
                color: None,
                pinned: false,
                private: false,
                review_at: None,
                created_at: 1,
                updated_at: 2,
            },
            tags: vec!["client".into()],
        }
    }

    #[test]
    fn roundtrip_encrypt_decrypt() {
        let rec = sample_record();
        let env = encrypt_change(&rec, "correct horse battery staple").unwrap();
        assert_eq!(env.version, 1);
        let out = decrypt_change(&env, "correct horse battery staple").unwrap();
        assert_eq!(out.note.title, "Title");
        assert_eq!(out.tags, vec!["client"]);
    }

    #[test]
    fn wrong_passphrase_fails_authentication() {
        let env = encrypt_bytes(b"secret payload", "pw-one").unwrap();
        assert!(decrypt_bytes(&env, "pw-two").is_err());
        assert_eq!(decrypt_bytes(&env, "pw-one").unwrap(), b"secret payload");
    }

    #[test]
    fn tampered_ciphertext_is_rejected() {
        let mut env = encrypt_bytes(b"secret payload", "pw").unwrap();
        env.ciphertext[0] ^= 0x01;
        assert!(decrypt_bytes(&env, "pw").is_err());
    }

    #[test]
    fn nonces_and_salts_are_unique_per_envelope() {
        let a = encrypt_bytes(b"same", "pw").unwrap();
        let b = encrypt_bytes(b"same", "pw").unwrap();
        assert_ne!(a.nonce, b.nonce);
        assert_ne!(a.salt, b.salt);
        assert_ne!(a.ciphertext, b.ciphertext);
    }

    #[test]
    fn file_roundtrip_is_atomic_and_readable() {
        let dir = tempfile::tempdir().unwrap();
        let rec = sample_record();
        let path = write_change_file(dir.path(), &rec, "pw").unwrap();
        assert!(path.exists());
        assert!(path.to_string_lossy().ends_with(".fnsync"));
        let back = read_change_file(&path, "pw").unwrap();
        assert_eq!(back.folder_path, "/tmp/demo");
        assert!(read_change_file(&path, "wrong").is_err());
    }

    #[test]
    fn unsupported_version_is_rejected() {
        let mut env = encrypt_bytes(b"x", "pw").unwrap();
        env.version = 9;
        assert!(matches!(
            decrypt_bytes(&env, "pw"),
            Err(SyncError::UnsupportedVersion(9))
        ));
    }
}
