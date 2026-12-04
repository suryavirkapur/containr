//! ML-DSA-65 release signing
//!
//! release binaries are signed with the post-quantum ML-DSA-65 signature
//! scheme. private keys are stored as the 32-byte seed preferred by FIPS 204,
//! encoded as base64. public keys and signatures are also base64-encoded when
//! they travel as files or release assets.

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use ml_dsa::{
    EncodedVerifyingKey, Generate, KeyExport, Keypair, MlDsa65, Seed,
    Signature, Signer, SigningKey, Verifier, VerifyingKey,
};

/// production ML-DSA-65 verifying key; rotation is in docs/updates.md
const TRUSTED_RELEASE_PUBLIC_KEY: &str = include_str!("../release-signing.pub");

pub type ReleaseSigningKey = SigningKey<MlDsa65>;
pub type ReleaseVerifyingKey = VerifyingKey<MlDsa65>;

#[derive(Debug, thiserror::Error)]
pub enum ReleaseSigningError {
    #[error("invalid base64: {0}")]
    InvalidBase64(#[from] base64::DecodeError),
    #[error("invalid ML-DSA key or signature encoding")]
    InvalidEncoding,
    #[error("the embedded release signing public key is invalid")]
    InvalidTrustedKey,
    #[error("ML-DSA signature verification failed")]
    VerificationFailed,
}

/// generates a new ML-DSA-65 signing key. callers must protect it: whoever
/// has this key can sign binaries that containr accepts as release updates
pub fn generate_signing_key() -> ReleaseSigningKey {
    SigningKey::<MlDsa65>::generate()
}

/// base64-encoded 32-byte private seed
pub fn encode_signing_key(key: &ReleaseSigningKey) -> String {
    BASE64.encode(key.to_bytes().as_slice())
}

pub fn decode_signing_key(
    encoded: &str,
) -> Result<ReleaseSigningKey, ReleaseSigningError> {
    let bytes = BASE64.decode(encoded.trim())?;
    let seed = Seed::try_from(bytes.as_slice())
        .map_err(|_| ReleaseSigningError::InvalidEncoding)?;
    Ok(SigningKey::from_seed(&seed))
}

/// public key paired with a signing key
pub fn verifying_key(key: &ReleaseSigningKey) -> ReleaseVerifyingKey {
    key.verifying_key()
}

/// base64-encoded ML-DSA-65 verifying key
pub fn encode_verifying_key(key: &ReleaseVerifyingKey) -> String {
    BASE64.encode(key.encode().as_slice())
}

pub fn decode_verifying_key(
    encoded: &str,
) -> Result<ReleaseVerifyingKey, ReleaseSigningError> {
    let bytes = BASE64.decode(encoded.trim())?;
    decode_verifying_key_bytes(&bytes)
        .ok_or(ReleaseSigningError::InvalidEncoding)
}

fn decode_verifying_key_bytes(bytes: &[u8]) -> Option<ReleaseVerifyingKey> {
    let encoded = EncodedVerifyingKey::<MlDsa65>::try_from(bytes).ok()?;
    Some(VerifyingKey::decode(&encoded))
}

/// signs `message` and returns the raw ML-DSA-65 signature bytes
pub fn sign_bytes(key: &ReleaseSigningKey, message: &[u8]) -> Vec<u8> {
    key.sign(message).encode().to_vec()
}

pub fn encode_signature(signature: &[u8]) -> String {
    BASE64.encode(signature)
}

pub fn decode_signature(
    encoded: &str,
) -> Result<Signature<MlDsa65>, ReleaseSigningError> {
    let bytes = BASE64.decode(encoded.trim())?;
    Signature::<MlDsa65>::try_from(bytes.as_slice())
        .map_err(|_| ReleaseSigningError::InvalidEncoding)
}

/// verifies a base64-encoded signature over `message`
pub fn verify_bytes(
    key: &ReleaseVerifyingKey,
    message: &[u8],
    encoded_signature: &str,
) -> Result<(), ReleaseSigningError> {
    let signature = decode_signature(encoded_signature)?;
    key.verify(message, &signature)
        .map_err(|_| ReleaseSigningError::VerificationFailed)
}

/// the production verifying key embedded into release binaries. an empty file
/// means signatures cannot be enforced yet and callers warn instead
pub fn trusted_verifying_key(
) -> Result<Option<ReleaseVerifyingKey>, ReleaseSigningError> {
    let encoded = TRUSTED_RELEASE_PUBLIC_KEY.trim();
    if encoded.is_empty() {
        return Ok(None);
    }
    decode_verifying_key(encoded)
        .map(Some)
        .map_err(|_| ReleaseSigningError::InvalidTrustedKey)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sign_and_verify_round_trip() {
        let key = generate_signing_key();
        let encoded_key = encode_signing_key(&key);
        let key = decode_signing_key(&encoded_key).expect("decode signing key");
        let public = verifying_key(&key);
        let message = b"containr release binary";

        let signature = encode_signature(&sign_bytes(&key, message));
        verify_bytes(&public, message, &signature).expect("valid signature");
    }

    #[test]
    fn public_key_encoding_round_trip() {
        let key = generate_signing_key();
        let public = verifying_key(&key);
        let encoded = encode_verifying_key(&public);
        let decoded =
            decode_verifying_key(&encoded).expect("decode public key");
        assert_eq!(decoded.encode(), public.encode());
    }

    #[test]
    fn tampered_binary_fails_verification() {
        let key = generate_signing_key();
        let public = verifying_key(&key);
        let signature = encode_signature(&sign_bytes(&key, b"original"));

        assert!(verify_bytes(&public, b"tampered", &signature).is_err());
    }

    #[test]
    fn wrong_key_fails_verification() {
        let key = generate_signing_key();
        let wrong = generate_signing_key();
        let wrong_public = verifying_key(&wrong);
        let signature = encode_signature(&sign_bytes(&key, b"release"));

        assert!(verify_bytes(&wrong_public, b"release", &signature).is_err());
    }

    #[test]
    fn malformed_keys_and_signatures_are_rejected() {
        assert!(decode_signing_key("not base64!!!").is_err());
        assert!(decode_signing_key("AQID").is_err());
        assert!(decode_verifying_key("AQID").is_err());
        assert!(decode_signature("AQID").is_err());
    }

    #[test]
    fn embedded_key_parses_when_configured() {
        let trusted =
            trusted_verifying_key().expect("embedded key should parse");
        assert_eq!(
            trusted.is_some(),
            !TRUSTED_RELEASE_PUBLIC_KEY.trim().is_empty()
        );
    }
}
