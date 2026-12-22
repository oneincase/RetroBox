use argon2::Argon2;
use chacha20poly1305::{
    aead::{Aead, KeyInit},
    ChaCha20Poly1305, Key, Nonce,
};
use rand::RngCore;

const MAGIC: &[u8; 4] = b"RBX1";
const SALT_LEN: usize = 16;
const NONCE_LEN: usize = 12;

#[derive(Clone, Debug)]
pub struct EnvelopeKey {
    password: Vec<u8>,
}

impl EnvelopeKey {
    pub fn from_password(password: impl AsRef<[u8]>) -> Self {
        Self {
            password: password.as_ref().to_vec(),
        }
    }

    pub fn encrypt(&self, plaintext: &[u8]) -> Result<Vec<u8>, String> {
        let mut salt = [0u8; SALT_LEN];
        let mut nonce = [0u8; NONCE_LEN];
        rand::thread_rng().fill_bytes(&mut salt);
        rand::thread_rng().fill_bytes(&mut nonce);
        let key = self.derive_key(&salt)?;
        let cipher = ChaCha20Poly1305::new(Key::from_slice(&key));
        let ciphertext = cipher
            .encrypt(Nonce::from_slice(&nonce), plaintext)
            .map_err(|_| "encryption failed".to_owned())?;
        let mut envelope = Vec::with_capacity(4 + SALT_LEN + NONCE_LEN + ciphertext.len());
        envelope.extend_from_slice(MAGIC);
        envelope.extend_from_slice(&salt);
        envelope.extend_from_slice(&nonce);
        envelope.extend_from_slice(&ciphertext);
        Ok(envelope)
    }

    pub fn decrypt(&self, envelope: &[u8]) -> Result<Vec<u8>, String> {
        if envelope.len() < 4 + SALT_LEN + NONCE_LEN || &envelope[..4] != MAGIC {
            return Err("invalid encrypted save envelope".to_owned());
        }
        let salt = &envelope[4..4 + SALT_LEN];
        let nonce = &envelope[4 + SALT_LEN..4 + SALT_LEN + NONCE_LEN];
        let key = self.derive_key(salt)?;
        let cipher = ChaCha20Poly1305::new(Key::from_slice(&key));
        cipher
            .decrypt(
                Nonce::from_slice(nonce),
                &envelope[4 + SALT_LEN + NONCE_LEN..],
            )
            .map_err(|_| "decryption failed".to_owned())
    }

    fn derive_key(&self, salt: &[u8]) -> Result<[u8; 32], String> {
        let mut key = [0u8; 32];
        Argon2::default()
            .hash_password_into(&self.password, salt, &mut key)
            .map_err(|e| e.to_string())?;
        Ok(key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn encrypt_round_trip_and_wrong_password_fails() {
        let key = EnvelopeKey::from_password("correct horse battery staple");
        let encrypted = key.encrypt(b"save state").unwrap();
        assert_ne!(encrypted, b"save state");
        assert_eq!(key.decrypt(&encrypted).unwrap(), b"save state");
        assert!(EnvelopeKey::from_password("wrong")
            .decrypt(&encrypted)
            .is_err());
    }
}
