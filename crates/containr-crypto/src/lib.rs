//! post-quantum tls key exchange for containr
//!
//! ring does not implement ML-KEM, so this crate composes rustls's ring
//! X25519 key exchange with RustCrypto's pure-rust ML-KEM-768. all other
//! primitives continue to come from rustls's ring provider.

use std::sync::Arc;

use rustls::crypto::{
    ActiveKeyExchange, CompletedKeyExchange, CryptoProvider, SharedSecret,
    SupportedKxGroup,
};
use rustls::ffdhe_groups::FfdheGroup;
use rustls::{CipherSuite, Error, NamedGroup, PeerMisbehaved, ProtocolVersion};

mod mlkem;
pub mod release_signing;

use mlkem::MLKEM768;

const INVALID_KEY_SHARE: Error =
    Error::PeerMisbehaved(PeerMisbehaved::InvalidKeyShare);

/// X25519MLKEM768 as assigned in the TLS supported groups registry.
///
/// key shares and the shared secret use the standardized hybrid ordering:
/// the ML-KEM-768 part first, then the X25519 part.
pub static X25519MLKEM768: &dyn SupportedKxGroup = &HybridX25519Mlkem768;

/// the rustls ring provider with X25519MLKEM768 preferred, keeping the
/// classical ring groups as fallbacks for peers without ML-KEM support
pub fn provider() -> CryptoProvider {
    let mut provider = rustls::crypto::ring::default_provider();
    provider.kx_groups.insert(0, X25519MLKEM768);
    provider
        .cipher_suites
        .retain(|suite| cipher_suite_has_256_bit_key(suite.suite()));
    provider
}

fn cipher_suite_has_256_bit_key(suite: CipherSuite) -> bool {
    !matches!(
        suite,
        CipherSuite::TLS13_AES_128_GCM_SHA256
            | CipherSuite::TLS_ECDHE_ECDSA_WITH_AES_128_GCM_SHA256
            | CipherSuite::TLS_ECDHE_RSA_WITH_AES_128_GCM_SHA256
    )
}

/// install the post-quantum provider as the rustls process default
pub fn install_default() -> Result<(), Arc<CryptoProvider>> {
    provider().install_default()
}

/// whether this provider offers the hybrid post-quantum group
pub fn offers_hybrid(provider: &CryptoProvider) -> bool {
    provider
        .kx_groups
        .iter()
        .any(|group| group.name() == NamedGroup::X25519MLKEM768)
}

/// names of the key exchange groups in preference order
pub fn kx_group_names(provider: &CryptoProvider) -> Vec<String> {
    provider
        .kx_groups
        .iter()
        .map(|group| format!("{:?}", group.name()))
        .collect()
}

#[derive(Debug)]
struct HybridX25519Mlkem768;

impl SupportedKxGroup for HybridX25519Mlkem768 {
    fn start(&self) -> Result<Box<dyn ActiveKeyExchange>, Error> {
        let classical = rustls::crypto::ring::kx_group::X25519.start()?;
        let post_quantum = MLKEM768.start()?;
        let combined_pub_key =
            concat_shares(post_quantum.pub_key(), classical.pub_key());

        Ok(Box::new(ActiveHybrid {
            classical,
            post_quantum,
            combined_pub_key,
        }))
    }

    fn start_and_complete(
        &self,
        client_share: &[u8],
    ) -> Result<CompletedKeyExchange, Error> {
        let (post_quantum_share, classical_share) =
            split_client_share(client_share).ok_or(INVALID_KEY_SHARE)?;

        let classical = rustls::crypto::ring::kx_group::X25519
            .start_and_complete(classical_share)?;
        let post_quantum = MLKEM768.start_and_complete(post_quantum_share)?;

        let combined_pub_key =
            concat_shares(&post_quantum.pub_key, &classical.pub_key);
        let secret = concat_shares(
            post_quantum.secret.secret_bytes(),
            classical.secret.secret_bytes(),
        );

        Ok(CompletedKeyExchange {
            group: self.name(),
            pub_key: combined_pub_key,
            secret: SharedSecret::from(secret),
        })
    }

    fn ffdhe_group(&self) -> Option<FfdheGroup<'static>> {
        None
    }

    fn name(&self) -> NamedGroup {
        NamedGroup::X25519MLKEM768
    }

    fn usable_for_version(&self, version: ProtocolVersion) -> bool {
        version == ProtocolVersion::TLSv1_3
    }
}

struct ActiveHybrid {
    classical: Box<dyn ActiveKeyExchange>,
    post_quantum: Box<dyn ActiveKeyExchange>,
    combined_pub_key: Vec<u8>,
}

impl ActiveKeyExchange for ActiveHybrid {
    fn complete(
        self: Box<Self>,
        peer_share: &[u8],
    ) -> Result<SharedSecret, Error> {
        let (post_quantum_share, classical_share) =
            split_server_share(peer_share).ok_or(INVALID_KEY_SHARE)?;

        let classical = self.classical.complete(classical_share)?;
        let post_quantum = self.post_quantum.complete(post_quantum_share)?;
        let secret = concat_shares(
            post_quantum.secret_bytes(),
            classical.secret_bytes(),
        );
        Ok(SharedSecret::from(secret))
    }

    fn hybrid_component(&self) -> Option<(NamedGroup, &[u8])> {
        Some((self.classical.group(), self.classical.pub_key()))
    }

    fn complete_hybrid_component(
        self: Box<Self>,
        peer_share: &[u8],
    ) -> Result<SharedSecret, Error> {
        self.classical.complete(peer_share)
    }

    fn pub_key(&self) -> &[u8] {
        &self.combined_pub_key
    }

    fn ffdhe_group(&self) -> Option<FfdheGroup<'static>> {
        None
    }

    fn group(&self) -> NamedGroup {
        NamedGroup::X25519MLKEM768
    }
}

fn concat_shares(post_quantum: &[u8], classical: &[u8]) -> Vec<u8> {
    let mut combined = Vec::with_capacity(post_quantum.len() + classical.len());
    combined.extend_from_slice(post_quantum);
    combined.extend_from_slice(classical);
    combined
}

fn split_client_share(share: &[u8]) -> Option<(&[u8], &[u8])> {
    split_share(share, mlkem::MLKEM768_ENCAPSULATION_KEY_LEN)
}

fn split_server_share(share: &[u8]) -> Option<(&[u8], &[u8])> {
    split_share(share, mlkem::MLKEM768_CIPHERTEXT_LEN)
}

fn split_share(
    share: &[u8],
    post_quantum_len: usize,
) -> Option<(&[u8], &[u8])> {
    if share.len() != post_quantum_len + X25519_LEN {
        return None;
    }
    Some(share.split_at(post_quantum_len))
}

const X25519_LEN: usize = 32;

#[cfg(test)]
mod tests;
