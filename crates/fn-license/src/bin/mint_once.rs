//! Run ONCE offline to mint exactly 2,000 Ed25519 license keys.
//! Refuses to run again if `minted.lock` already exists and never writes the private key to disk.
//!
//! Key material is generated with the OS CSPRNG (`getrandom`) and the signing
//! key is zeroized before the process exits.

use ed25519_dalek::{Signer, SigningKey};
use fn_license::{MAX_LICENSES, encode_key, license_message};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use zeroize::Zeroize;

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

    let mut seed = [0u8; 32];
    getrandom::fill(&mut seed)?;
    // `SigningKey` implements `ZeroizeOnDrop`: dropping it scrubs the secret.
    let signing_key = SigningKey::from_bytes(&seed);
    seed.zeroize();
    let pubkey_bytes = signing_key.verifying_key().to_bytes();

    let mut keys_file = fs::File::create(out_dir.join("licenses_2000_PRIVATE.txt"))?;
    let mut hashes_file = fs::File::create(out_dir.join("licenses_sha256_manifest.txt"))?;

    for serial in 1..=MAX_LICENSES {
        let mut nonce = [0u8; 8];
        getrandom::fill(&mut nonce)?;
        let sig = signing_key.sign(&license_message(serial, nonce));
        let key = encode_key(serial, nonce, &sig);
        writeln!(keys_file, "{key}")?;

        // blake3 keeps the manifest dependency-light; it is a hash of the key,
        // never of secret material.
        let hash = blake3::hash(key.as_bytes());
        writeln!(hashes_file, "{serial:04}: {hash}")?;
    }

    let mut pk_file = fs::File::create(out_dir.join("embedded_pubkey_bytes.rs"))?;
    writeln!(
        pk_file,
        "pub const EMBEDDED_PUBKEY: [u8; 32] = {pubkey_bytes:?};"
    )?;
    println!("Minted {MAX_LICENSES} keys. Private key dropped without persisting.");
    Ok(())
}
