//! Phase 3 end-to-end encrypted change-file sync engine.
//!
//! Writes encrypted ChaCha20-Poly1305 change envelopes into a user-chosen sync
//! folder (iCloud Drive, OneDrive, Dropbox, or a NAS). No company server needed.

use argon2::Argon2;
use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{ChaCha20Poly1305, Nonce};
use fn_core::NoteRecord;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;
use thiserror::Error;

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

pub fn derive_key(passphrase: &str, salt: &[u8; 16]) -> Result<[u8; 32], SyncError> {
    let mut key = [0u8; 32];
    Argon2::default()
        .hash_password_into(passphrase.as_bytes(), salt, &mut key)
        .map_err(|_| SyncError::Kdf)?;
    Ok(key)
}

pub fn encrypt_bytes(plaintext: &[u8], passphrase: &str) -> Result<EncryptedEnvelope, SyncError> {
    let mut salt = [0u8; 16];
    let mut nonce_bytes = [0u8; 12];
    rand::thread_rng().fill_bytes(&mut salt);
    rand::thread_rng().fill_bytes(&mut nonce_bytes);

    let key = derive_key(passphrase, &salt)?;
    let cipher = ChaCha20Poly1305::new((&key).into());
    let ciphertext = cipher
        .encrypt(Nonce::from_slice(&nonce_bytes), plaintext)
        .map_err(|_| SyncError::Crypto)?;

    Ok(EncryptedEnvelope {
        version: 1,
        salt,
        nonce: nonce_bytes,
        ciphertext,
    })
}

pub fn decrypt_bytes(env: &EncryptedEnvelope, passphrase: &str) -> Result<Vec<u8>, SyncError> {
    let key = derive_key(passphrase, &env.salt)?;
    let cipher = ChaCha20Poly1305::new((&key).into());
    cipher
        .decrypt(Nonce::from_slice(&env.nonce), env.ciphertext.as_ref())
        .map_err(|_| SyncError::Crypto)
}

pub fn encrypt_change(record: &ChangeRecord, passphrase: &str) -> Result<EncryptedEnvelope, SyncError> {
    let plaintext = serde_json::to_vec(record)?;
    encrypt_bytes(&plaintext, passphrase)
}

pub fn decrypt_change(env: &EncryptedEnvelope, passphrase: &str) -> Result<ChangeRecord, SyncError> {
    let plaintext = decrypt_bytes(env, passphrase)?;
    Ok(serde_json::from_slice(&plaintext)?)
}

pub fn write_change_file(
    sync_dir: &Path,
    record: &ChangeRecord,
    passphrase: &str,
) -> Result<std::path::PathBuf, SyncError> {
    fs::create_dir_all(sync_dir)?;
    let env = encrypt_change(record, passphrase)?;
    let filename = format!("{}-{}-{}.fnsync", record.updated_at, record.device_id, record.note.folder_uid);
    let path = sync_dir.join(filename);
    fs::write(&path, serde_json::to_vec(&env)?)?;
    Ok(path)
}
