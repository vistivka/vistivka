//! Account passwords and sign-in tokens sealed with a master password, so the
//! data folder can move between computers (Windows, Linux) with them.
//! Argon2id turns the password into a key; ChaCha20-Poly1305 seals the whole
//! map as one blob. Only the key, never the password, is remembered, and only
//! on this computer.

use std::collections::HashMap;

use anyhow::{anyhow, Result};
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, CHACHA20_POLY1305, NONCE_LEN};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};

pub type Key = [u8; 32];

/// Binds the sealed data to this format.
const AAD: &[u8] = b"vistivka-vault-1";

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Kdf {
    pub algorithm: String,
    pub memory_kib: u32,
    pub iterations: u32,
    pub parallelism: u32,
    pub salt: String,
}

/// The file in the data folder.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Sealed {
    pub version: u32,
    pub kdf: Kdf,
    pub nonce: String,
    pub data: String,
}

fn random<const N: usize>() -> Result<[u8; N]> {
    let mut b = [0u8; N];
    SystemRandom::new()
        .fill(&mut b)
        .map_err(|_| anyhow!("no system randomness"))?;
    Ok(b)
}

/// Fresh parameters for a new master password: 64 MiB, 3 passes (about half a
/// second), so guessing it from a stolen folder is slow.
pub fn new_kdf() -> Result<Kdf> {
    Ok(Kdf {
        algorithm: "argon2id".into(),
        memory_kib: 64 * 1024,
        iterations: 3,
        parallelism: 1,
        salt: B64.encode(random::<16>()?),
    })
}

pub fn derive(password: &str, kdf: &Kdf) -> Result<Key> {
    if kdf.algorithm != "argon2id" {
        return Err(anyhow!("unknown key derivation: {}", kdf.algorithm));
    }
    let salt = B64.decode(&kdf.salt)?;
    let params = argon2::Params::new(kdf.memory_kib, kdf.iterations, kdf.parallelism, Some(32))
        .map_err(|e| anyhow!("key derivation: {e}"))?;
    let mut key = [0u8; 32];
    argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, params)
        .hash_password_into(password.as_bytes(), &salt, &mut key)
        .map_err(|e| anyhow!("key derivation: {e}"))?;
    Ok(key)
}

fn cipher(key: &Key) -> Result<LessSafeKey> {
    let k = UnboundKey::new(&CHACHA20_POLY1305, key).map_err(|_| anyhow!("bad key"))?;
    Ok(LessSafeKey::new(k))
}

pub fn seal(key: &Key, kdf: &Kdf, map: &HashMap<String, String>) -> Result<Sealed> {
    seal_with(key, kdf, map, AAD)
}

fn seal_with(
    key: &Key,
    kdf: &Kdf,
    map: &HashMap<String, String>,
    aad: &'static [u8],
) -> Result<Sealed> {
    let nonce = random::<NONCE_LEN>()?;
    let mut data = serde_json::to_vec(map)?;
    cipher(key)?
        .seal_in_place_append_tag(
            Nonce::assume_unique_for_key(nonce),
            Aad::from(aad),
            &mut data,
        )
        .map_err(|_| anyhow!("encryption failed"))?;
    Ok(Sealed {
        version: 1,
        kdf: kdf.clone(),
        nonce: B64.encode(nonce),
        data: B64.encode(data),
    })
}

/// The secrets, or None if the key is wrong (or the file was damaged).
pub fn open(key: &Key, sealed: &Sealed) -> Option<HashMap<String, String>> {
    open_with(key, sealed, AAD)
}

fn open_with(key: &Key, sealed: &Sealed, aad: &'static [u8]) -> Option<HashMap<String, String>> {
    let nonce: [u8; NONCE_LEN] = B64.decode(&sealed.nonce).ok()?.try_into().ok()?;
    let mut data = B64.decode(&sealed.data).ok()?;
    let plain = cipher(key)
        .ok()?
        .open_in_place(
            Nonce::assume_unique_for_key(nonce),
            Aad::from(aad),
            &mut data,
        )
        .ok()?;
    serde_json::from_slice(plain).ok()
}

pub fn encode_key(key: &Key) -> String {
    B64.encode(key)
}

pub fn decode_key(s: &str) -> Option<Key> {
    B64.decode(s.trim()).ok()?.try_into().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_wrong_password() {
        let mut kdf = new_kdf().unwrap();
        kdf.memory_kib = 1024; // keep the test fast
        let key = derive("correct horse", &kdf).unwrap();
        let map = HashMap::from([("a".to_string(), "secret".to_string())]);
        let sealed = seal(&key, &kdf, &map).unwrap();
        let json = serde_json::to_string(&sealed).unwrap();
        assert!(!json.contains("secret"));
        let back: Sealed = serde_json::from_str(&json).unwrap();
        assert_eq!(
            open(&derive("correct horse", &back.kdf).unwrap(), &back),
            Some(map)
        );
        assert_eq!(open(&derive("wrong", &back.kdf).unwrap(), &back), None);
    }
}
