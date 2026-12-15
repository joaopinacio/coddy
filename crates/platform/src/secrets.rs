use std::fmt;

use anyhow::{Context, anyhow, bail};
use chacha20poly1305::aead::{Aead, Generate, KeyInit};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};

const KEY_BYTES: usize = 32;
const NONCE_BYTES: usize = 12;

#[derive(Clone)]
pub struct SecretKey([u8; KEY_BYTES]);

impl SecretKey {
    pub fn from_hex(value: &str) -> anyhow::Result<Self> {
        let digits = value.trim().as_bytes();
        if digits.len() != KEY_BYTES * 2 {
            bail!("secret key must be {} hex characters", KEY_BYTES * 2);
        }
        let mut bytes = [0_u8; KEY_BYTES];
        let (pairs, _) = digits.as_chunks::<2>();
        for (byte, [high, low]) in bytes.iter_mut().zip(pairs) {
            *byte = (hex_value(*high)? << 4) | hex_value(*low)?;
        }
        Ok(Self(bytes))
    }
}

fn hex_value(digit: u8) -> anyhow::Result<u8> {
    match digit {
        b'0'..=b'9' => Ok(digit - b'0'),
        b'a'..=b'f' => Ok(digit - b'a' + 10),
        b'A'..=b'F' => Ok(digit - b'A' + 10),
        _ => bail!("secret key must contain only hex characters"),
    }
}

impl fmt::Debug for SecretKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SecretKey(<redacted>)")
    }
}

pub struct SecretBox {
    cipher: ChaCha20Poly1305,
}

impl SecretBox {
    pub fn new(key: &SecretKey) -> Self {
        Self {
            cipher: ChaCha20Poly1305::new(&Key::from(key.0)),
        }
    }

    pub fn seal(&self, plaintext: &[u8]) -> anyhow::Result<Vec<u8>> {
        let nonce =
            Nonce::try_generate().map_err(|_| anyhow!("system randomness is unavailable"))?;
        let ciphertext = self
            .cipher
            .encrypt(&nonce, plaintext)
            .map_err(|_| anyhow!("encryption failed"))?;
        let mut sealed = Vec::with_capacity(NONCE_BYTES + ciphertext.len());
        sealed.extend_from_slice(&nonce);
        sealed.extend_from_slice(&ciphertext);
        Ok(sealed)
    }

    pub fn open(&self, sealed: &[u8]) -> anyhow::Result<Vec<u8>> {
        let (nonce, ciphertext) = sealed
            .split_at_checked(NONCE_BYTES)
            .context("sealed message is shorter than its nonce")?;
        let nonce =
            Nonce::try_from(nonce).map_err(|_| anyhow!("sealed message has a bad nonce"))?;
        self.cipher
            .decrypt(&nonce, ciphertext)
            .map_err(|_| anyhow!("decryption failed, wrong key or damaged data"))
    }
}

#[cfg(test)]
mod tests {
    use super::{SecretBox, SecretKey};

    fn key(byte: &str) -> SecretKey {
        SecretKey::from_hex(&byte.repeat(32)).unwrap()
    }

    #[test]
    fn opens_what_it_sealed() {
        let secrets = SecretBox::new(&key("ab"));

        let sealed = secrets.seal(b"refresh-token").unwrap();

        assert_eq!(secrets.open(&sealed).unwrap(), b"refresh-token");
    }

    #[test]
    fn sealed_bytes_do_not_contain_the_plaintext() {
        let secrets = SecretBox::new(&key("ab"));

        let sealed = secrets.seal(b"refresh-token").unwrap();

        assert!(!sealed.windows(13).any(|part| part == b"refresh-token"));
    }

    #[test]
    fn sealing_twice_gives_different_bytes() {
        let secrets = SecretBox::new(&key("ab"));

        assert_ne!(
            secrets.seal(b"same").unwrap(),
            secrets.seal(b"same").unwrap()
        );
    }

    #[test]
    fn another_key_cannot_open() {
        let sealed = SecretBox::new(&key("ab")).seal(b"secret").unwrap();

        assert!(SecretBox::new(&key("cd")).open(&sealed).is_err());
    }

    #[test]
    fn a_tampered_message_is_rejected() {
        let secrets = SecretBox::new(&key("ab"));
        let mut sealed = secrets.seal(b"secret").unwrap();
        let last = sealed.len() - 1;
        sealed[last] ^= 1;

        assert!(secrets.open(&sealed).is_err());
    }

    #[test]
    fn a_message_shorter_than_a_nonce_is_rejected() {
        assert!(SecretBox::new(&key("ab")).open(&[1, 2, 3]).is_err());
    }

    #[test]
    fn rejects_a_key_of_the_wrong_length() {
        assert!(SecretKey::from_hex("abcd").is_err());
    }

    #[test]
    fn rejects_a_key_that_is_not_hex() {
        assert!(SecretKey::from_hex(&"zz".repeat(32)).is_err());
    }

    #[test]
    fn debug_output_hides_the_key() {
        assert_eq!(format!("{:?}", key("ab")), "SecretKey(<redacted>)");
    }
}
