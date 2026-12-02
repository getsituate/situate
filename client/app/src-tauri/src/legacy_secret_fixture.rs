use chacha20poly1305::{
    XChaCha20Poly1305,
    aead::{Aead, KeyInit, Payload},
};
use serde_json::{Value, json};
use situate_core::ai_storage::KeyStore;
use std::path::Path;

// v2026.12.4 used the nonce's hex encoding as the standalone record's key ID.
pub(crate) fn standalone(root: &Path, scope: &str, data: &[u8], keys: &impl KeyStore) -> String {
    let key = [7; 32];
    let key_id = "03".repeat(24);
    let name = format!("{scope}:{key_id}");
    keys.set(&name, &key).unwrap();
    let mut record = envelope(&key, scope.as_bytes(), data);
    record["key_id"] = json!(key_id);
    std::fs::write(root.join(".situate/ai-connection.json"), record.to_string()).unwrap();
    name
}

pub(crate) fn envelope(key: &[u8; 32], aad: &[u8], data: &[u8]) -> Value {
    let nonce = [3; 24];
    let ciphertext = XChaCha20Poly1305::new(key.into())
        .encrypt((&nonce).into(), Payload { msg: data, aad })
        .unwrap();
    json!({"version": 1, "nonce": nonce, "ciphertext": ciphertext})
}
