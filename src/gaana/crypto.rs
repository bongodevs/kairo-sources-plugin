use aes::Aes128;
use aes::cipher::generic_array::GenericArray;
use aes::cipher::{BlockDecryptMut, KeyIvInit};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use kairo_plugin_api::PluginError;

type Aes128CbcDec = cbc::Decryptor<Aes128>;

const HLS_BASE_URL: &str = "https://vodhlsgaana-ebw.akamaized.net/";

pub(crate) fn decrypt_stream_path(
    encrypted: &str,
    key: &[u8; 16],
    iv: &[u8; 16],
) -> Result<String, PluginError> {
    let offset = encrypted
        .chars()
        .next()
        .and_then(|ch| ch.to_digit(10))
        .ok_or_else(|| PluginError::suspicious("Gaana stream payload has an invalid offset"))?
        as usize;
    let skip = offset + 16;
    if skip >= encrypted.len() {
        return Err(PluginError::suspicious("Gaana stream payload is too short"));
    }

    let ciphertext_b64 = &encrypted[skip..];
    if ciphertext_b64.len() % 4 == 1 {
        return Err(PluginError::suspicious("Gaana stream payload is not valid Base64"));
    }
    let pad = (4 - ciphertext_b64.len() % 4) % 4;
    let padded = format!("{ciphertext_b64}{}", &"==="[..pad]);
    let mut ciphertext = STANDARD
        .decode(padded.as_bytes())
        .map_err(|_| PluginError::suspicious("Gaana stream payload is not valid Base64"))?;

    if ciphertext.is_empty() || !ciphertext.len().is_multiple_of(16) {
        return Err(PluginError::suspicious("Gaana stream ciphertext has invalid block length"));
    }

    let mut cipher = Aes128CbcDec::new_from_slices(key, iv)
        .map_err(|_| PluginError::fault("Gaana stream cipher initialization failed"))?;
    for block in ciphertext.as_chunks_mut::<16>().0 {
        cipher.decrypt_block_mut(GenericArray::from_mut_slice(block));
    }

    let text: String = ciphertext
        .iter()
        .copied()
        .filter(|byte| (0x20..=0x7E).contains(byte))
        .map(char::from)
        .collect();

    let Some(idx) = text.find("hls/") else {
        return Err(PluginError::suspicious("Gaana stream response did not contain an HLS path"));
    };
    let path = &text[idx..];
    if path.chars().any(char::is_whitespace) {
        return Err(PluginError::suspicious("Gaana stream path is malformed"));
    }
    Ok(format!("{HLS_BASE_URL}{path}"))
}

#[cfg(test)]
pub(crate) fn encrypt_for_test(path: &str, key: &[u8; 16], iv: &[u8; 16]) -> String {
    use aes::cipher::BlockEncryptMut;
    type Aes128CbcEnc = cbc::Encryptor<Aes128>;

    let mut plaintext = path.as_bytes().to_vec();
    while !plaintext.len().is_multiple_of(16) {
        plaintext.push(0);
    }
    let mut cipher = Aes128CbcEnc::new_from_slices(key, iv).expect("valid key/iv");
    for block in plaintext.as_chunks_mut::<16>().0 {
        cipher.encrypt_block_mut(GenericArray::from_mut_slice(block));
    }
    format!("0{}{}", "x".repeat(15), STANDARD.encode(plaintext))
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEST_KEY: &[u8; 16] = b"1234567890abcdef";
    const TEST_IV: &[u8; 16] = b"fedcba0987654321";

    #[test]
    fn round_trips_valid_stream_path() {
        let path = "hls/46542362/26219963/index.m3u8";
        let encrypted = encrypt_for_test(path, TEST_KEY, TEST_IV);
        let url = decrypt_stream_path(&encrypted, TEST_KEY, TEST_IV).expect("decrypt");
        assert_eq!(url, format!("{HLS_BASE_URL}{path}"));
    }

    #[test]
    fn decrypt_errors_return_source_errors_without_panics() {
        for bad in [
            "",
            "xabcdef",
            "0short",
            "0xxxxxxxxxxxxxxx!!!",
            "0xxxxxxxxxxxxxxxYWJjZA==",
            "0xxxxxxxxxxxxxxxA",
        ] {
            assert!(
                decrypt_stream_path(bad, TEST_KEY, TEST_IV).is_err(),
                "expected error for {bad:?}"
            );
        }

        // Valid AES block, but decrypted text has no "hls/" prefix.
        let encrypted = encrypt_for_test("mp4/no-hls-here.mp4", TEST_KEY, TEST_IV);
        assert!(decrypt_stream_path(&encrypted, TEST_KEY, TEST_IV).is_err());
    }
}
