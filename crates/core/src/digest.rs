use sha2::{Digest, Sha256};

/// `sha256:<hex>` digest of raw bytes.
pub fn sha256(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    format!("sha256:{}", hex::encode(h.finalize()))
}

/// Digest of a serializable value using canonical JSON (sorted keys, no whitespace).
pub fn digest_json<T: serde::Serialize>(v: &T) -> String {
    let j = serde_json::to_value(v).expect("serializable");
    sha256(crate::value::canonical_json(&j).as_bytes())
}
