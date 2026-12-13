//! OpenPGP with rPGP: reading keys, making one, encrypting, signing,
//! decrypting and checking signatures; the Web Key Directory address of a
//! mail address and the Autocrypt header. No storage and no mail here
//! (that is `pgpmail.rs`).

use std::io::Cursor;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{anyhow, bail, Result};
use base64::Engine;
use pgp::composed::{
    ArmorOptions, CleartextSignedMessage, DecryptionOptions, Deserializable, DetachedSignature,
    EncryptionCaps, Esk, KeyType, Message, MessageBuilder, PublicOrSecret, SecretKeyParamsBuilder,
    SignedPublicKey, SignedPublicSubKey, SignedSecretKey, SubkeyParamsBuilder, TheRing,
};
use pgp::crypto::{ecc_curve::ECCCurve, hash::HashAlgorithm, sym::SymmetricKeyAlgorithm};
use pgp::packet::{Signature, SignatureType};
use pgp::ser::Serialize;
use pgp::types::{
    CompressionAlgorithm, ExpirationDuration, KeyDetails, KeyId, Password, SigningKey, Timestamp,
    VerifyingKey,
};
use rand::thread_rng;

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02X}")).collect()
}

fn secs(t: Timestamp) -> i64 {
    SystemTime::from(t)
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

/// The fingerprint, as upper-case hex.
pub fn fingerprint(k: &impl KeyDetails) -> String {
    format!("{:X}", k.fingerprint())
}

/// The mail address in a User ID ("Name <a@b>" or a bare address), in lower case.
pub fn uid_email(uid: &str) -> Option<String> {
    let s = match (uid.rfind('<'), uid.rfind('>')) {
        (Some(a), Some(b)) if b > a => &uid[a + 1..b],
        _ => uid,
    };
    let s = s.trim();
    (s.contains('@') && !s.contains(' ')).then(|| s.to_lowercase())
}

pub fn uid_name(uid: &str) -> String {
    match uid.rfind('<') {
        Some(i) => uid[..i].trim().trim_matches('"').trim().to_string(),
        None if uid.contains('@') => String::new(),
        None => uid.trim().to_string(),
    }
}

pub fn user_ids(k: &SignedPublicKey) -> Vec<String> {
    k.details
        .users
        .iter()
        .map(|u| String::from_utf8_lossy(u.id.id()).into_owned())
        .collect()
}

pub fn emails(k: &SignedPublicKey) -> Vec<String> {
    let mut out: Vec<String> = user_ids(k).iter().filter_map(|u| uid_email(u)).collect();
    out.dedup();
    out
}

// ---- what a key can do -----------------------------------------------------

#[derive(Clone, Copy, PartialEq)]
enum Use {
    Encrypt,
    Sign,
}

fn newest<'a>(sigs: &'a [Signature], types: &[SignatureType]) -> Option<&'a Signature> {
    sigs.iter()
        .filter(|s| s.typ().is_some_and(|t| types.contains(&t)))
        .max_by_key(|s| s.created().map(secs).unwrap_or(0))
}

fn expiry(created: i64, sig: Option<&Signature>) -> Option<i64> {
    match sig?.key_expiration_time()? {
        ExpirationDuration::Expiring { duration } => Some(created + i64::from(duration.get())),
        ExpirationDuration::NoExpiration => None,
    }
}

fn allows(sig: &Signature, u: Use) -> bool {
    let f = sig.key_flags();
    match u {
        Use::Encrypt => f.encrypt_comms() || f.encrypt_storage(),
        Use::Sign => f.sign(),
    }
}

/// The primary key's newest self-signature on a User ID (or a direct one).
fn primary_sig(k: &SignedPublicKey) -> Option<&Signature> {
    const CERTS: [SignatureType; 4] = [
        SignatureType::CertGeneric,
        SignatureType::CertPersona,
        SignatureType::CertCasual,
        SignatureType::CertPositive,
    ];
    k.details
        .users
        .iter()
        .filter_map(|u| newest(&u.signatures, &CERTS))
        .chain(newest(&k.details.direct_signatures, &[SignatureType::Key]))
        .max_by_key(|s| s.created().map(secs).unwrap_or(0))
}

fn sub_ok(sigs: &[Signature], created: i64, now: i64, u: Use) -> bool {
    if sigs
        .iter()
        .any(|s| s.typ() == Some(SignatureType::SubkeyRevocation))
    {
        return false;
    }
    let Some(b) = newest(sigs, &[SignatureType::SubkeyBinding]) else {
        return false;
    };
    !expiry(created, Some(b)).is_some_and(|e| e <= now) && allows(b, u)
}

/// What a key is, for the list of keys.
pub struct Facts {
    pub user_ids: Vec<String>,
    pub emails: Vec<String>,
    pub created: i64,
    pub expires: Option<i64>,
    pub revoked: bool,
    pub algorithm: String,
    pub can_encrypt: bool,
    pub can_sign: bool,
}

pub fn facts(k: &SignedPublicKey, now: i64) -> Facts {
    let created = secs(k.primary_key.created_at());
    let psig = primary_sig(k);
    let expires = expiry(created, psig);
    let revoked = !k.details.revocation_signatures.is_empty();
    let alive = !revoked && !expires.is_some_and(|e| e <= now);
    let can_sign = alive
        && (psig.is_some_and(|s| allows(s, Use::Sign))
            || k.public_subkeys
                .iter()
                .any(|s| sub_ok(&s.signatures, secs(s.key.created_at()), now, Use::Sign)));
    Facts {
        user_ids: user_ids(k),
        emails: emails(k),
        created,
        expires,
        revoked,
        algorithm: algorithm_name(k),
        can_encrypt: alive && encryption_key(k, now).is_some(),
        can_sign,
    }
}

fn algorithm_name(k: &SignedPublicKey) -> String {
    let a = format!("{:?}", k.primary_key.algorithm());
    match a.as_str() {
        "EdDSALegacy" | "Ed25519" => "Ed25519".into(),
        "RSA" | "RSAEncrypt" | "RSASign" => "RSA".into(),
        _ => a,
    }
}

/// The part of a key messages are encrypted to: its newest usable encryption
/// subkey, or the primary key itself (an old RSA key without subkeys).
pub enum EncKey<'a> {
    Primary(&'a SignedPublicKey),
    Sub(&'a SignedPublicSubKey),
}

pub fn encryption_key(k: &SignedPublicKey, now: i64) -> Option<EncKey<'_>> {
    let sub = k
        .public_subkeys
        .iter()
        .filter(|s| sub_ok(&s.signatures, secs(s.key.created_at()), now, Use::Encrypt))
        .max_by_key(|s| secs(s.key.created_at()));
    if let Some(s) = sub {
        return Some(EncKey::Sub(s));
    }
    let primary_ok = k.primary_key.algorithm().can_encrypt()
        && primary_sig(k).is_none_or(|s| allows(s, Use::Encrypt) || s.key_flags().sign());
    primary_ok.then_some(EncKey::Primary(k))
}

/// The part of a secret key that signs: a signing subkey, or the primary key.
pub fn signing_key(sk: &SignedSecretKey, now: i64) -> &dyn SigningKey {
    sk.secret_subkeys
        .iter()
        .filter(|s| sub_ok(&s.signatures, secs(s.key.created_at()), now, Use::Sign))
        .max_by_key(|s| secs(s.key.created_at()))
        .map(|s| &s.key as &dyn SigningKey)
        .unwrap_or(&sk.primary_key)
}

/// Key ids of every part of a key (to match a message's recipients and a
/// signature's issuer).
pub fn key_ids(k: &SignedPublicKey) -> Vec<String> {
    std::iter::once(hex(k.primary_key.legacy_key_id().as_ref()))
        .chain(
            k.public_subkeys
                .iter()
                .map(|s| hex(s.key.legacy_key_id().as_ref())),
        )
        .collect()
}

fn fingerprints(k: &SignedPublicKey) -> Vec<String> {
    std::iter::once(fingerprint(&k.primary_key))
        .chain(k.public_subkeys.iter().map(|s| fingerprint(&s.key)))
        .collect()
}

// ---- keys in and out --------------------------------------------------------

/// Armored blocks of the given kinds ("PUBLIC KEY BLOCK", "MESSAGE"…) in a text.
pub fn blocks(text: &str, kinds: &[&str]) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(i) = rest.find("-----BEGIN PGP ") {
        let after = &rest[i..];
        let Some(k) = after[15..].find("-----") else {
            break;
        };
        let kind = &after[15..15 + k];
        let end = format!("-----END PGP {kind}-----");
        let Some(j) = after.find(&end) else { break };
        if kinds.contains(&kind) {
            out.push(after[..j + end.len()].to_string());
        }
        rest = &after[j + end.len()..];
    }
    out
}

// Short-lived lists while reading keys: boxing would buy nothing.
#[allow(clippy::large_enum_variant)]
pub enum AnyKey {
    Public(SignedPublicKey),
    Secret(SignedSecretKey),
}

/// Every key in a text or a file (armored blocks one after another, or
/// binary). Keys whose own signatures do not hold are left out.
pub fn read_keys(data: &[u8]) -> Result<Vec<AnyKey>> {
    let text = String::from_utf8_lossy(data);
    let mut found = Vec::new();
    if text.contains("-----BEGIN PGP") {
        for b in blocks(&text, &["PUBLIC KEY BLOCK", "PRIVATE KEY BLOCK"]) {
            let (it, _) = PublicOrSecret::from_armor_many(Cursor::new(b.into_bytes()))?;
            for k in it {
                found.push(k?);
            }
        }
    } else {
        for k in PublicOrSecret::from_bytes_many(Cursor::new(data.to_vec()))? {
            found.push(k?);
        }
    }
    Ok(found
        .into_iter()
        .filter_map(|k| match k {
            PublicOrSecret::Public(p) => p.verify_bindings().is_ok().then_some(AnyKey::Public(p)),
            PublicOrSecret::Secret(s) => s.verify_bindings().is_ok().then_some(AnyKey::Secret(s)),
        })
        .collect())
}

pub fn armor_public(k: &SignedPublicKey) -> Result<String> {
    Ok(k.to_armored_string(ArmorOptions::default())?)
}

pub fn armor_secret(k: &SignedSecretKey) -> Result<String> {
    Ok(k.to_armored_string(ArmorOptions::default())?)
}

pub fn public_of(sk: &SignedSecretKey) -> SignedPublicKey {
    sk.to_public_key()
}

pub fn parse_public(armored: &str) -> Result<SignedPublicKey> {
    Ok(SignedPublicKey::from_string(armored)?.0)
}

pub fn parse_secret(armored: &str) -> Result<SignedSecretKey> {
    Ok(SignedSecretKey::from_string(armored)?.0)
}

/// A new key for a mail address: Ed25519 to sign, X25519 to encrypt (the
/// kind GnuPG, Thunderbird and phones all read), locked with `password`.
pub fn generate(name: &str, email: &str, password: &str) -> Result<SignedSecretKey> {
    let uid = if name.trim().is_empty() {
        format!("<{email}>")
    } else {
        format!("{} <{email}>", name.trim())
    };
    let pw = Some(password.to_string()).filter(|p| !p.is_empty());
    let mut p = SecretKeyParamsBuilder::default();
    p.key_type(KeyType::Ed25519Legacy)
        .can_certify(true)
        .can_sign(true)
        .can_encrypt(EncryptionCaps::None)
        .primary_user_id(uid)
        // What others' programs should use with this key. Without these GnuPG
        // falls back to SHA-1 when it signs and encrypts to us, and SHA-1 with
        // Ed25519 is refused (rightly) when the signature is checked.
        .preferred_hash_algorithms(
            vec![
                HashAlgorithm::Sha256,
                HashAlgorithm::Sha512,
                HashAlgorithm::Sha384,
                HashAlgorithm::Sha224,
            ]
            .into(),
        )
        .preferred_symmetric_algorithms(
            vec![
                SymmetricKeyAlgorithm::AES256,
                SymmetricKeyAlgorithm::AES192,
                SymmetricKeyAlgorithm::AES128,
            ]
            .into(),
        )
        .preferred_compression_algorithms(
            vec![
                CompressionAlgorithm::ZLIB,
                CompressionAlgorithm::ZIP,
                CompressionAlgorithm::Uncompressed,
            ]
            .into(),
        )
        .passphrase(pw.clone())
        .subkeys(vec![SubkeyParamsBuilder::default()
            .key_type(KeyType::ECDH(ECCCurve::Curve25519Legacy))
            .can_encrypt(EncryptionCaps::All)
            .passphrase(pw)
            .build()
            .map_err(|e| anyhow!("{e}"))?]);
    let params = p.build().map_err(|e| anyhow!("{e}"))?;
    Ok(params.generate(thread_rng())?)
}

/// Does `pw` open this secret key? (A key without a password opens with any.)
pub fn opens(sk: &SignedSecretKey, pw: &Password) -> bool {
    let primary = sk
        .primary_key
        .unlock(pw, |_, _| Ok(()))
        .is_ok_and(|r| r.is_ok());
    primary
        || sk
            .secret_subkeys
            .iter()
            .any(|s| s.key.unlock(pw, |_, _| Ok(())).is_ok_and(|r| r.is_ok()))
}

/// The same secret key locked with another password (for a backup copy).
pub fn relock(sk: &SignedSecretKey, old: &Password, new: &Password) -> Result<SignedSecretKey> {
    let mut k = sk.clone();
    k.primary_key.remove_password(old)?;
    k.primary_key.set_password(thread_rng(), new)?;
    for s in &mut k.secret_subkeys {
        s.key.remove_password(old)?;
        s.key.set_password(thread_rng(), new)?;
    }
    Ok(k)
}

// ---- messages ---------------------------------------------------------------

/// Encrypt `plain` to each key (`hidden`: without naming it, for Bcc), and
/// sign it with `signer` if given. ASCII armored.
pub fn encrypt(
    plain: Vec<u8>,
    to: &[(&SignedPublicKey, bool)],
    signer: Option<(&SignedSecretKey, Password)>,
) -> Result<String> {
    let now = now();
    let mut rng = thread_rng();
    let mut b =
        MessageBuilder::from_bytes("", plain).seipd_v1(&mut rng, SymmetricKeyAlgorithm::AES256);
    for (k, hidden) in to {
        let enc = encryption_key(k, now)
            .ok_or_else(|| anyhow!("no-encryption-key:{}", fingerprint(&k.primary_key)))?;
        match (enc, hidden) {
            (EncKey::Sub(s), false) => b.encrypt_to_key(&mut rng, s)?,
            (EncKey::Sub(s), true) => b.encrypt_to_key_anonymous(&mut rng, s)?,
            (EncKey::Primary(p), false) => b.encrypt_to_key(&mut rng, &p.primary_key)?,
            (EncKey::Primary(p), true) => b.encrypt_to_key_anonymous(&mut rng, &p.primary_key)?,
        };
    }
    if let Some((sk, pw)) = signer {
        b.sign(signing_key(sk, now), pw, HashAlgorithm::Sha256);
    }
    Ok(b.to_armored_string(&mut rng, ArmorOptions::default())?)
}

/// A detached signature over `data` (PGP/MIME signs the MIME part as it is sent).
pub fn sign_detached(data: &[u8], sk: &SignedSecretKey, pw: &Password) -> Result<String> {
    let key = Box::new(signing_key(sk, now()));
    let sig =
        DetachedSignature::sign_binary_data(thread_rng(), &key, pw, HashAlgorithm::Sha256, data)?;
    Ok(sig.to_armored_string(ArmorOptions::default())?)
}

/// Who an encrypted message is for: the key ids in it ("0000000000000000":
/// not named).
pub fn recipients(armored: &str) -> Result<Vec<String>> {
    let (m, _) = Message::from_string(armored)?;
    let Message::Encrypted { esk, .. } = &m else {
        bail!("not-encrypted")
    };
    Ok(esk
        .iter()
        .filter_map(|e| match e {
            Esk::PublicKeyEncryptedSessionKey(p) => p
                .id()
                .ok()
                .map(|id| hex(id.as_ref()))
                .or_else(|| p.fingerprint().ok().flatten().map(|f| format!("{f:X}"))),
            Esk::SymKeyEncryptedSessionKey(_) => None,
        })
        .collect())
}

/// Does a secret key match one of a message's recipients?
pub fn is_for(sk: &SignedSecretKey, recipients: &[String]) -> bool {
    is_named_for(sk, recipients) || recipients.iter().any(|r| r.chars().all(|c| c == '0'))
}

/// Is a secret key one of a message's named recipients?
pub fn is_named_for(sk: &SignedSecretKey, recipients: &[String]) -> bool {
    let p = sk.to_public_key();
    let mine: Vec<String> = key_ids(&p).into_iter().chain(fingerprints(&p)).collect();
    recipients.iter().any(|r| mine.contains(r))
}

/// A signature, checked.
#[derive(Clone, Debug, PartialEq)]
pub enum Checked {
    /// Good, by this key (index in the keys given).
    Good(usize),
    /// The key it names is there, and the signature does not hold.
    Bad(usize),
    /// Signed by a key that is not there (its id).
    Unknown(String),
}

#[derive(Clone, Debug)]
pub struct SigCheck {
    pub checked: Checked,
    pub created: Option<i64>,
}

/// The issuer of a signature: fingerprints and key ids it names.
fn issuers(sig: &Signature) -> Vec<String> {
    sig.issuer_fingerprint()
        .iter()
        .map(|f| format!("{f:X}"))
        .chain(
            sig.issuer_key_id()
                .iter()
                .map(|id: &&KeyId| hex(id.as_ref())),
        )
        .collect()
}

/// The part of a key that made a signature.
#[derive(Clone, Copy)]
pub enum Part<'a> {
    Primary(&'a SignedPublicKey),
    Sub(&'a SignedPublicSubKey),
}

impl Part<'_> {
    fn as_dyn(&self) -> &dyn VerifyingKey {
        match self {
            Part::Primary(k) => *k,
            Part::Sub(s) => *s,
        }
    }
}

/// The key (index) and its parts that a signature names.
fn signer_of<'a>(sig: &Signature, ring: &'a [SignedPublicKey]) -> Option<(usize, Vec<Part<'a>>)> {
    let names = issuers(sig);
    ring.iter().enumerate().find_map(|(i, k)| {
        let mut parts = Vec::new();
        if names.iter().any(|n| {
            *n == fingerprint(&k.primary_key) || *n == hex(k.primary_key.legacy_key_id().as_ref())
        }) {
            parts.push(Part::Primary(k));
        }
        for s in &k.public_subkeys {
            if names
                .iter()
                .any(|n| *n == fingerprint(&s.key) || *n == hex(s.key.legacy_key_id().as_ref()))
            {
                parts.push(Part::Sub(s));
            }
        }
        (!parts.is_empty()).then_some((i, parts))
    })
}

fn check_one(
    sig: &Signature,
    ring: &[SignedPublicKey],
    verify: impl Fn(Part<'_>) -> bool,
) -> SigCheck {
    let checked = match signer_of(sig, ring) {
        Some((i, parts)) => {
            if parts.into_iter().any(verify) {
                Checked::Good(i)
            } else {
                Checked::Bad(i)
            }
        }
        None => Checked::Unknown(issuers(sig).into_iter().next().unwrap_or_default()),
    };
    SigCheck {
        checked,
        created: sig.created().map(secs),
    }
}

/// What came out of an encrypted message.
pub struct Plain {
    pub data: Vec<u8>,
    pub signatures: Vec<SigCheck>,
}

/// Decrypt with the secret keys given (each with its password), and check the
/// signatures inside against `ring`.
pub fn decrypt(
    armored: &str,
    keys: &[(&SignedSecretKey, Password)],
    ring: &[SignedPublicKey],
) -> Result<Plain> {
    let (m, _) = Message::from_string(armored)?;
    // GnuPG 2.4 writes its own AEAD packet (type 20) to keys it made itself,
    // which people bring along: read it too.
    let secrets = TheRing {
        secret_keys: keys.iter().map(|(k, _)| *k).collect(),
        key_passwords: keys.iter().map(|(_, p)| p).collect(),
        decrypt_options: DecryptionOptions::new().enable_gnupg_aead(),
        ..Default::default()
    };
    let (mut m, _) = m.decrypt_the_ring(secrets, true)?;
    m = m.decompress()?;
    if m.is_compressed() {
        m = m.decompress()?;
    }
    let data = m.as_data_vec()?;
    Ok(Plain {
        data,
        signatures: message_signatures(&m, ring),
    })
}

fn message_signatures(m: &Message<'_>, ring: &[SignedPublicKey]) -> Vec<SigCheck> {
    let Message::Signed { reader, .. } = m else {
        return Vec::new();
    };
    let n = reader.num_signatures().unwrap_or(0);
    (0..n)
        .filter_map(|i| {
            let sig = reader.signature(i).ok().flatten()?;
            Some(check_one(sig, ring, |k| {
                m.verify_nested_explicit(i, k.as_dyn()).is_ok()
            }))
        })
        .collect()
}

/// Check a detached signature over `data`.
pub fn verify_detached(
    data: &[u8],
    armored_sig: &str,
    ring: &[SignedPublicKey],
) -> Result<Vec<SigCheck>> {
    let sigs: Vec<DetachedSignature> = if armored_sig.contains("-----BEGIN PGP") {
        DetachedSignature::from_string_many(armored_sig)?
            .0
            .collect::<Result<Vec<_>, _>>()?
    } else {
        DetachedSignature::from_bytes_many(Cursor::new(armored_sig.as_bytes().to_vec()))?
            .collect::<Result<Vec<_>, _>>()?
    };
    Ok(sigs
        .iter()
        .map(|d| {
            check_one(&d.signature, ring, |k| match k {
                Part::Primary(p) => d.verify(p, data).is_ok(),
                Part::Sub(s) => d.verify(s, data).is_ok(),
            })
        })
        .collect())
}

/// A clear-signed text ("-----BEGIN PGP SIGNED MESSAGE-----"): its text and
/// the signatures, checked.
pub fn verify_cleartext(text: &str, ring: &[SignedPublicKey]) -> Result<(String, Vec<SigCheck>)> {
    let (m, _) = CleartextSignedMessage::from_string(text)?;
    let checks = m
        .signatures()
        .iter()
        .map(|sig| {
            // `verify` tries each signature with the key this one names.
            check_one(sig, ring, |k| match k {
                Part::Primary(p) => m.verify(p).is_ok(),
                Part::Sub(s) => m.verify(s).is_ok(),
            })
        })
        .collect();
    Ok((m.signed_text(), checks))
}

// ---- finding keys -----------------------------------------------------------

/// z-base-32, as the Web Key Directory spells the hash of a local part.
fn zbase32(data: &[u8]) -> String {
    const ALPHABET: &[u8] = b"ybndrfg8ejkmcpqxot1uwisza345h769";
    let mut out = String::new();
    let (mut buf, mut bits) = (0u32, 0u32);
    for &b in data {
        buf = (buf << 8) | u32::from(b);
        bits += 8;
        while bits >= 5 {
            out.push(ALPHABET[((buf >> (bits - 5)) & 31) as usize] as char);
            bits -= 5;
        }
    }
    if bits > 0 {
        out.push(ALPHABET[((buf << (5 - bits)) & 31) as usize] as char);
    }
    out
}

/// The Web Key Directory addresses of a mail address: the advanced one
/// (openpgpkey.<domain>) and the direct one.
pub fn wkd_urls(email: &str) -> Option<[String; 2]> {
    let (local, domain) = email.trim().rsplit_once('@')?;
    let domain = domain.to_lowercase();
    let hash = zbase32(
        ring::digest::digest(
            &ring::digest::SHA1_FOR_LEGACY_USE_ONLY,
            local.to_lowercase().as_bytes(),
        )
        .as_ref(),
    );
    let l = crate::net::url_encode(local);
    Some([
        format!("https://openpgpkey.{domain}/.well-known/openpgpkey/{domain}/hu/{hash}?l={l}"),
        format!("https://{domain}/.well-known/openpgpkey/hu/{hash}?l={l}"),
    ])
}

/// The Autocrypt header's value for an outgoing letter: the address and the key.
pub fn autocrypt_header(email: &str, k: &SignedPublicKey) -> Result<String> {
    let mut bin = Vec::new();
    k.to_writer(&mut bin)?;
    let data = base64::engine::general_purpose::STANDARD.encode(bin);
    // Spaces let the header be folded; readers ignore them.
    let chunks: Vec<&str> = data
        .as_bytes()
        .chunks(72)
        .map(|c| std::str::from_utf8(c).unwrap_or_default())
        .collect();
    Ok(format!("addr={email}; keydata={}", chunks.join(" ")))
}

/// The key in an Autocrypt header, if it is for `from` (the letter's sender).
pub fn autocrypt_key(value: &str, from: &str) -> Option<SignedPublicKey> {
    let mut addr = None;
    let mut data = None;
    for attr in value.split(';') {
        let (k, v) = attr.split_once('=')?;
        match k.trim() {
            "addr" => addr = Some(v.trim().to_lowercase()),
            "keydata" => data = Some(v.split_whitespace().collect::<String>()),
            k if !k.starts_with('_') && k != "prefer-encrypt" => return None,
            _ => {}
        }
    }
    let from = from.trim().to_lowercase();
    if addr? != from {
        return None;
    }
    let bin = base64::engine::general_purpose::STANDARD
        .decode(data?)
        .ok()?;
    read_keys(&bin).ok()?.into_iter().find_map(|k| match k {
        AnyKey::Public(p) if emails(&p).contains(&from) => Some(p),
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(name: &str, email: &str, pw: &str) -> SignedSecretKey {
        generate(name, email, pw).unwrap()
    }

    #[test]
    fn makes_a_key_that_reads_back() {
        let sk = key("Тест Ключ", "me@example.test", "secret");
        let pk = public_of(&sk);
        let f = facts(&pk, now());
        assert_eq!(f.emails, vec!["me@example.test"]);
        assert_eq!(f.user_ids, vec!["Тест Ключ <me@example.test>"]);
        assert!(f.can_encrypt && f.can_sign && !f.revoked && f.expires.is_none());
        assert_eq!(f.algorithm, "Ed25519");
        assert!(opens(&sk, &"secret".into()));
        assert!(!opens(&sk, &"wrong".into()));
        // Out as text and in again, the public and the secret key.
        let both = format!(
            "{}\n{}",
            armor_public(&pk).unwrap(),
            armor_secret(&sk).unwrap()
        );
        let keys = read_keys(both.as_bytes()).unwrap();
        assert_eq!(keys.len(), 2);
        assert!(
            matches!(&keys[0], AnyKey::Public(p) if fingerprint(&p.primary_key) == fingerprint(&sk.primary_key))
        );
        assert!(matches!(&keys[1], AnyKey::Secret(_)));
        // Binary too.
        let mut bin = Vec::new();
        pk.to_writer(&mut bin).unwrap();
        assert_eq!(read_keys(&bin).unwrap().len(), 1);
        // A backup copy under another password.
        let other = relock(&sk, &"secret".into(), &"backup".into()).unwrap();
        assert!(opens(&other, &"backup".into()) && !opens(&other, &"secret".into()));
    }

    #[test]
    fn encrypts_signs_decrypts_and_checks() {
        let alice = key("Alice", "alice@example.test", "a-pw");
        let bob = key("Bob", "bob@example.test", "");
        let (apub, bpub) = (public_of(&alice), public_of(&bob));
        let text = "Content-Type: text/plain; charset=utf-8\r\n\r\nПривіт, Боб!\r\n"
            .as_bytes()
            .to_vec();
        let armored = encrypt(
            text.clone(),
            &[(&bpub, false), (&apub, true)],
            Some((&alice, "a-pw".into())),
        )
        .unwrap();
        assert!(armored.starts_with("-----BEGIN PGP MESSAGE-----"));
        // Bob is named, Alice (hidden) is not.
        let r = recipients(&armored).unwrap();
        assert!(is_for(&bob, &r));
        assert!(r.iter().any(|x| x == "0000000000000000"));
        let ring = vec![apub.clone(), bpub.clone()];
        let p = decrypt(&armored, &[(&bob, Password::empty())], &ring).unwrap();
        assert_eq!(p.data, text);
        assert_eq!(p.signatures.len(), 1);
        assert_eq!(p.signatures[0].checked, Checked::Good(0), "signed by Alice");
        // Without Alice's key, the signature is unknown; Alice reads it too.
        let p = decrypt(
            &armored,
            &[(&alice, "a-pw".into())],
            std::slice::from_ref(&bpub),
        )
        .unwrap();
        assert!(matches!(p.signatures[0].checked, Checked::Unknown(_)));
        // Wrong password, someone else's key.
        assert!(decrypt(&armored, &[(&alice, "nope".into())], &ring).is_err());
        let carol = key("", "carol@example.test", "");
        assert!(!is_for(
            &carol,
            &recipients(&encrypt(b"x".to_vec(), &[(&bpub, false)], None).unwrap()).unwrap()
        ));
    }

    #[test]
    fn detached_and_clear_signatures() {
        let alice = key("Alice", "alice@example.test", "pw");
        let apub = public_of(&alice);
        let data = b"Content-Type: text/plain\r\n\r\nsigned text\r\n";
        let sig = sign_detached(data, &alice, &"pw".into()).unwrap();
        assert!(sig.starts_with("-----BEGIN PGP SIGNATURE-----"));
        let ok = verify_detached(data, &sig, std::slice::from_ref(&apub)).unwrap();
        assert_eq!(ok[0].checked, Checked::Good(0));
        let bad = verify_detached(
            b"Content-Type: text/plain\r\n\r\nchanged\r\n",
            &sig,
            std::slice::from_ref(&apub),
        )
        .unwrap();
        assert_eq!(bad[0].checked, Checked::Bad(0));
        let unknown = verify_detached(data, &sig, &[]).unwrap();
        assert!(matches!(&unknown[0].checked, Checked::Unknown(id) if !id.is_empty()));

        let clear = CleartextSignedMessage::sign(
            thread_rng(),
            "Hello\n- dashed line\n",
            &Box::new(signing_key(&alice, now())),
            &"pw".into(),
        )
        .unwrap()
        .to_armored_string(ArmorOptions::default())
        .unwrap();
        let (text, checks) = verify_cleartext(&clear, std::slice::from_ref(&apub)).unwrap();
        assert!(text.contains("- dashed line"));
        assert_eq!(checks[0].checked, Checked::Good(0));
        let forged = clear.replace("Hello", "Hullo");
        assert_eq!(
            verify_cleartext(&forged, std::slice::from_ref(&apub))
                .unwrap()
                .1[0]
                .checked,
            Checked::Bad(0)
        );
    }

    #[test]
    fn web_key_directory_address() {
        // The example from the Web Key Directory draft.
        let [adv, direct] = wkd_urls("Joe.Doe@Example.ORG").unwrap();
        assert_eq!(
            adv,
            "https://openpgpkey.example.org/.well-known/openpgpkey/example.org/hu/iy9q119eutrkn8s1mk4r39qejnbu3n5q?l=Joe.Doe"
        );
        assert_eq!(direct, "https://example.org/.well-known/openpgpkey/hu/iy9q119eutrkn8s1mk4r39qejnbu3n5q?l=Joe.Doe");
        assert!(wkd_urls("not an address").is_none());
    }

    #[test]
    fn autocrypt_header_round_trip() {
        let sk = key("A", "a@example.test", "");
        let pk = public_of(&sk);
        let h = autocrypt_header("a@example.test", &pk).unwrap();
        assert!(h.starts_with("addr=a@example.test; keydata="));
        let back = autocrypt_key(&h, "A@Example.test").unwrap();
        assert_eq!(fingerprint(&back.primary_key), fingerprint(&pk.primary_key));
        // For someone else, or with an attribute it does not know: not taken.
        assert!(autocrypt_key(&h, "b@example.test").is_none());
        assert!(autocrypt_key(&format!("{h}; critical=1"), "a@example.test").is_none());
        assert!(autocrypt_key(&format!("{h}; _note=1"), "a@example.test").is_some());
    }

    #[test]
    fn user_id_parts() {
        assert_eq!(
            uid_email("Ann Lee <Ann@Example.org>").as_deref(),
            Some("ann@example.org")
        );
        assert_eq!(
            uid_email("ann@example.org").as_deref(),
            Some("ann@example.org")
        );
        assert_eq!(uid_email("Just a name"), None);
        assert_eq!(uid_name("\"Ann Lee\" <ann@example.org>"), "Ann Lee");
        assert_eq!(uid_name("ann@example.org"), "");
        let text = "intro\n-----BEGIN PGP MESSAGE-----\nAAA\n-----END PGP MESSAGE-----\ntail\n-----BEGIN PGP PUBLIC KEY BLOCK-----\nBBB\n-----END PGP PUBLIC KEY BLOCK-----";
        assert_eq!(
            blocks(text, &["MESSAGE"]),
            vec!["-----BEGIN PGP MESSAGE-----\nAAA\n-----END PGP MESSAGE-----"]
        );
        assert_eq!(blocks(text, &["PUBLIC KEY BLOCK"]).len(), 1);
    }
}
