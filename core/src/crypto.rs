//! AES-256-GCM primitives. See docs/FORMAT.md for the exact layouts.
use crate::{Error, Result};
use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Key, Nonce};
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use hkdf::Hkdf;
use rand::RngCore;
use sha2::{Digest, Sha256};

pub type MasterKey = [u8; 32];

/// Plaintext bytes per encrypted segment. With the 16 byte tag a segment is
/// exactly 64 KiB, so 512 KiB transfer chunks always hold whole segments.
pub const SEG_PLAIN: usize = 65520;
pub const SEG_CIPHER: usize = SEG_PLAIN + 16;

pub fn random<const N: usize>() -> [u8; N] {
    let mut out = [0u8; N];
    rand::rngs::OsRng.fill_bytes(&mut out);
    out
}

pub fn random_id() -> String {
    hex(&random::<12>())
}

pub fn hex(b: &[u8]) -> String {
    data_encoding::HEXLOWER.encode(b)
}

pub fn unhex(s: &str) -> Result<Vec<u8>> {
    data_encoding::HEXLOWER
        .decode(s.as_bytes())
        .map_err(|_| Error::Corrupt("bad hex".into()))
}

pub fn sha256_hex(data: &[u8]) -> String {
    hex(&Sha256::digest(data))
}

fn cipher(key: &[u8; 32]) -> Aes256Gcm {
    Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(key))
}

/// Encrypt a small value with a random nonce: `nonce || ciphertext`.
pub fn seal(key: &[u8; 32], aad: &[u8], plain: &[u8]) -> Vec<u8> {
    let nonce = random::<12>();
    let ct = cipher(key)
        .encrypt(Nonce::from_slice(&nonce), Payload { msg: plain, aad })
        .expect("AES-GCM encryption of an in-memory buffer cannot fail");
    [nonce.as_slice(), &ct].concat()
}

pub fn open(key: &[u8; 32], aad: &[u8], sealed: &[u8]) -> Result<Vec<u8>> {
    if sealed.len() < 28 {
        return Err(Error::Corrupt("sealed value too short".into()));
    }
    cipher(key)
        .decrypt(
            Nonce::from_slice(&sealed[..12]),
            Payload {
                msg: &sealed[12..],
                aad,
            },
        )
        .map_err(|_| Error::Corrupt("decryption failed".into()))
}

pub fn seal_b64(key: &[u8; 32], aad: &[u8], plain: &[u8]) -> String {
    B64.encode(seal(key, aad, plain))
}

pub fn open_b64(key: &[u8; 32], aad: &[u8], text: &str) -> Result<Vec<u8>> {
    let raw = B64
        .decode(text)
        .map_err(|_| Error::Corrupt("bad base64".into()))?;
    open(key, aad, &raw)
}

/// Cipher for one stored part. Every upload attempt uses a fresh random salt,
/// so a (key, nonce) pair can never be reused with different plaintext.
pub struct PartCipher {
    cipher: Aes256Gcm,
    aad: Vec<u8>,
}

impl PartCipher {
    pub fn new(master: &MasterKey, salt: &[u8], blob: &str, part: u32) -> Self {
        let mut key = [0u8; 32];
        let info = [b"stowage/part/v1", blob.as_bytes(), &part.to_be_bytes()].concat();
        Hkdf::<Sha256>::new(Some(salt), master)
            .expand(&info, &mut key)
            .expect("32 bytes is a valid HKDF length");
        Self {
            cipher: cipher(&key),
            aad: info,
        }
    }

    fn nonce(seg: u64, last: bool) -> [u8; 12] {
        let mut n = [0u8; 12];
        n[..8].copy_from_slice(&seg.to_be_bytes());
        n[11] = last as u8;
        n
    }

    pub fn encrypt(&self, seg: u64, last: bool, plain: &[u8]) -> Vec<u8> {
        self.cipher
            .encrypt(
                Nonce::from_slice(&Self::nonce(seg, last)),
                Payload {
                    msg: plain,
                    aad: &self.aad,
                },
            )
            .expect("AES-GCM encryption of an in-memory buffer cannot fail")
    }

    pub fn decrypt(&self, seg: u64, last: bool, ct: &[u8]) -> Result<Vec<u8>> {
        self.cipher
            .decrypt(
                Nonce::from_slice(&Self::nonce(seg, last)),
                Payload {
                    msg: ct,
                    aad: &self.aad,
                },
            )
            .map_err(|_| Error::Corrupt("file segment failed authentication".into()))
    }
}

/// Number of segments for a plaintext length (an empty part has one).
pub fn segments(plain: u64) -> u64 {
    plain.div_ceil(SEG_PLAIN as u64).max(1)
}

pub fn cipher_len(plain: u64) -> u64 {
    plain + segments(plain) * 16
}

/// A secret wrapped under a password-derived key.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct KeySlot {
    pub salt: String,
    pub m: u32,
    pub t: u32,
    pub p: u32,
    pub wrapped: String,
}

fn kdf(password: &[u8], salt: &[u8], m: u32, t: u32, p: u32) -> Result<[u8; 32]> {
    // Parameters come from the channel, so bound them before allocating.
    if !(8..=262_144).contains(&m) || !(1..=10).contains(&t) || !(1..=4).contains(&p) {
        return Err(Error::Corrupt(
            "unreasonable key derivation settings".into(),
        ));
    }
    let params = argon2::Params::new(m, t, p, Some(32)).map_err(|e| Error::Other(e.to_string()))?;
    let mut out = [0u8; 32];
    argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, params)
        .hash_password_into(password, salt, &mut out)
        .map_err(|e| Error::Other(e.to_string()))?;
    Ok(out)
}

impl KeySlot {
    pub fn wrap(master: &MasterKey, password: &str) -> Result<Self> {
        let salt = random::<16>();
        // Tests use a cheap KDF; real drives use 64 MiB, 3 passes.
        let (m, t, p) = if cfg!(test) || std::env::var_os("STOWAGE_FAST_KDF").is_some() {
            (64, 1, 1)
        } else {
            (65536, 3, 1)
        };
        let k = kdf(password.as_bytes(), &salt, m, t, p)?;
        Ok(Self {
            salt: B64.encode(salt),
            m,
            t,
            p,
            wrapped: seal_b64(&k, b"stowage/keyslot/v1", master),
        })
    }

    pub fn unwrap(&self, password: &str) -> Result<MasterKey> {
        let salt = B64
            .decode(&self.salt)
            .map_err(|_| Error::Corrupt("bad salt".into()))?;
        let k = kdf(password.as_bytes(), &salt, self.m, self.t, self.p)?;
        open_b64(&k, b"stowage/keyslot/v1", &self.wrapped)
            .map_err(|_| Error::Invalid("Wrong password or recovery key".into()))?
            .try_into()
            .map_err(|_| Error::Corrupt("bad key length".into()))
    }
}

/// A 160-bit recovery key, grouped for writing down.
pub fn new_recovery_key() -> String {
    data_encoding::BASE32_NOPAD
        .encode(&random::<20>())
        .as_bytes()
        .chunks(4)
        .map(|c| String::from_utf8_lossy(c).into_owned())
        .collect::<Vec<_>>()
        .join("-")
}

pub fn normalize_recovery_key(s: &str) -> String {
    let flat: String = s
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect::<String>()
        .to_ascii_uppercase();
    flat.as_bytes()
        .chunks(4)
        .map(|c| String::from_utf8_lossy(c).into_owned())
        .collect::<Vec<_>>()
        .join("-")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seal_detects_tampering_and_wrong_context() {
        let k = random::<32>();
        let mut s = seal(&k, b"a", b"hello");
        assert_eq!(open(&k, b"a", &s).unwrap(), b"hello");
        assert!(open(&k, b"b", &s).is_err());
        *s.last_mut().unwrap() ^= 1;
        assert!(open(&k, b"a", &s).is_err());
    }

    #[test]
    fn part_segments_cannot_be_reordered_or_truncated() {
        let c = PartCipher::new(&random(), &random::<16>(), "blob", 0);
        let ct = c.encrypt(0, false, b"data");
        assert_eq!(c.decrypt(0, false, &ct).unwrap(), b"data");
        assert!(c.decrypt(1, false, &ct).is_err());
        assert!(c.decrypt(0, true, &ct).is_err());
    }

    #[test]
    fn keyslot_and_recovery_key() {
        let master = random::<32>();
        let key = new_recovery_key();
        let slot = KeySlot::wrap(&master, &key).unwrap();
        let typed = key.to_lowercase().replace('-', " ");
        assert_eq!(
            slot.unwrap(&normalize_recovery_key(&typed)).unwrap(),
            master
        );
        assert!(slot.unwrap("nope").is_err());
    }
}
