//! Steam's symmetric encryption scheme for depot content.
//!
//! The first 16 bytes are the IV encrypted with AES-256-ECB; the remainder is
//! AES-256-CBC with PKCS#7 padding under that IV.

use aes::Aes256;
use aes::cipher::block_padding::{NoPadding, Pkcs7};
use aes::cipher::{BlockDecryptMut, BlockEncryptMut, KeyInit, KeyIvInit};

use crate::Error;

/// Decrypts `data` with a 32-byte depot key.
pub fn symmetric_decrypt(data: &[u8], key: &[u8; 32]) -> Result<Vec<u8>, Error> {
    if data.len() < 32 || !data.len().is_multiple_of(16) {
        return Err(Error::Content(
            "encrypted payload has invalid length".into(),
        ));
    }
    let mut iv = [0u8; 16];
    iv.copy_from_slice(&data[..16]);
    ecb::Decryptor::<Aes256>::new(key.into())
        .decrypt_padded_mut::<NoPadding>(&mut iv)
        .map_err(|_| Error::Content("IV decryption failed".into()))?;
    cbc::Decryptor::<Aes256>::new(key.into(), (&iv).into())
        .decrypt_padded_vec_mut::<Pkcs7>(&data[16..])
        .map_err(|_| Error::Content("payload decryption failed (wrong key?)".into()))
}

/// Encrypts `data` with Steam's scheme (used for tests and local caches).
pub fn symmetric_encrypt(data: &[u8], key: &[u8; 32], iv: [u8; 16]) -> Vec<u8> {
    let mut enc_iv = iv;
    ecb::Encryptor::<Aes256>::new(key.into())
        .encrypt_padded_mut::<NoPadding>(&mut enc_iv, 16)
        .expect("16-byte block");
    let body = cbc::Encryptor::<Aes256>::new(key.into(), (&iv).into())
        .encrypt_padded_vec_mut::<Pkcs7>(data);
    let mut out = Vec::with_capacity(16 + body.len());
    out.extend_from_slice(&enc_iv);
    out.extend_from_slice(&body);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let key = [7u8; 32];
        for len in [0usize, 1, 15, 16, 17, 1000] {
            let plain: Vec<u8> = (0..len).map(|i| i as u8).collect();
            let enc = symmetric_encrypt(&plain, &key, [9u8; 16]);
            assert_eq!(symmetric_decrypt(&enc, &key).unwrap(), plain);
        }
    }

    #[test]
    fn wrong_key_fails() {
        let enc = symmetric_encrypt(b"secret data here", &[1u8; 32], [0u8; 16]);
        assert!(symmetric_decrypt(&enc, &[2u8; 32]).is_err());
        assert!(symmetric_decrypt(&[0u8; 5], &[2u8; 32]).is_err());
    }
}
