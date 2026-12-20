//! Micro-benchmark for the encrypted sync envelope engine (Argon2id dominates).
use fn_sync::{decrypt_bytes, encrypt_bytes};
use std::hint::black_box;
use std::time::Instant;

fn main() {
    let payload = vec![b'x'; 16 * 1024];
    let iterations = 12;
    let t = Instant::now();
    let mut envelopes = Vec::with_capacity(iterations);
    for _ in 0..iterations {
        let env = encrypt_bytes(&payload, "correct horse battery staple").unwrap();
        envelopes.push(env);
    }
    let encrypt_ms = t.elapsed().as_secs_f64() * 1000.0;

    let t = Instant::now();
    for env in &envelopes {
        let plain = decrypt_bytes(env, "correct horse battery staple").unwrap();
        black_box(plain.len());
    }
    let decrypt_ms = t.elapsed().as_secs_f64() * 1000.0;

    println!(
        "{{\"bench\":\"fn-sync\",\"payload_bytes\":16384,\"iterations\":{iterations},\"encrypt_ms\":{encrypt_ms:.2},\"decrypt_ms\":{decrypt_ms:.2}}}"
    );
}
