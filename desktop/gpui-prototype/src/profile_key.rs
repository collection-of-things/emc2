use base64::{Engine, engine::general_purpose::STANDARD};
use zeroize::Zeroizing;

pub(crate) const KEY_BYTES: usize = 32;
pub(crate) const BASE64_KEY_BYTES: usize = 44;

/// A base64 install key for the mail service. Never include it in logs or arguments.
pub struct InstallKey(Zeroizing<String>);

impl InstallKey {
    pub(crate) fn from_plaintext(plaintext: &[u8; BASE64_KEY_BYTES]) -> Option<Self> {
        let mut decoded = Zeroizing::new([0; KEY_BYTES]);
        if !matches!(
            STANDARD.decode_slice(plaintext, &mut *decoded),
            Ok(KEY_BYTES)
        ) {
            return None;
        }
        let text = std::str::from_utf8(plaintext).ok()?;
        Some(Self(Zeroizing::new(text.to_owned())))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_44_byte_install_key_decodes_into_exactly_32_bytes() {
        let encoded = STANDARD.encode([11; KEY_BYTES]);
        let bytes = encoded.as_bytes().try_into().unwrap();
        let key = InstallKey::from_plaintext(bytes).expect("canonical install key rejected");
        assert_eq!(key.as_str(), encoded);
    }

    #[test]
    fn rejects_install_keys_with_wrong_length_or_noncanonical_bits() {
        let too_long = STANDARD.encode([0; KEY_BYTES + 1]);
        let too_short = STANDARD.encode([0; KEY_BYTES - 1]);
        let mut noncanonical = *b"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=";
        noncanonical[BASE64_KEY_BYTES - 2] = b'B';
        for bytes in [
            too_long.as_bytes().try_into().unwrap(),
            too_short.as_bytes().try_into().unwrap(),
            &noncanonical,
        ] {
            assert!(InstallKey::from_plaintext(bytes).is_none());
        }
    }
}
