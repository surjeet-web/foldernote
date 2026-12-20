//! Run ONCE offline to mint exactly 2,000 Ed25519 license keys.
//! Refuses to run again if `minted.lock` already exists and never writes the private key to disk.

use ed25519_dalek::{Signer, SigningKey};
use fn_license::{encode_key, license_message, MAX_LICENSES};
use rand::rngs::OsRng;
use rand::RngCore;
use sha2::{Digest, Sha256};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let out_dir = PathBuf::from(
        std::env::args()
            .nth(1)
            .unwrap_or_else(|| "./mint_output".to_string()),
    );
    fs::create_dir_all(&out_dir)?;

    let mut lock_file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(out_dir.join("minted.lock"))
        .map_err(|_| "REFUSED: minted.lock already exists.")?;
    writeln!(lock_file, "Minted {MAX_LICENSES} one-time offline keys.")?;

    let signing_key = SigningKey::generate(&mut OsRng);
    let pubkey_bytes = signing_key.verifying_key().to_bytes();

    let mut keys_file = fs::File::create(out_dir.join("licenses_2000_PRIVATE.txt"))?;
    let mut hashes_file = fs::File::create(out_dir.join("licenses_sha256_manifest.txt"))?;

    for serial in 1..=MAX_LICENSES {
        let mut nonce = [0u8; 8];
        OsRng.fill_bytes(&mut nonce);
        let sig = signing_key.sign(&license_message(serial, nonce));
        let key = encode_key(serial, nonce, &sig);
        writeln!(keys_file, "{key}")?;

        let mut hasher = Sha256::new();
        hasher.update(key.as_bytes());
        writeln!(hashes_file, "{serial:04}: {:x}", hasher.finalize())?;
    }
    drop(signing_key);

    let mut pk_file = fs::File::create(out_dir.join("embedded_pubkey_bytes.rs"))?;
    writeln!(pk_file, "pub const EMBEDDED_PUBKEY: [u8; 32] = {:?};", pubkey_bytes)?;
    println!("Minted {MAX_LICENSES} keys. Private key dropped without persisting.");
    Ok(())
}
