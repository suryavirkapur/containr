//! ML-KEM-768 as a rustls key exchange primitive

use ml_kem::kem::{Decapsulate, Encapsulate, Kem};
use ml_kem::{KeyExport, MlKem768 as MlKem768Params, TryKeyInit};
use rustls::crypto::{
    ActiveKeyExchange, CompletedKeyExchange, SharedSecret, SupportedKxGroup,
};
use rustls::ffdhe_groups::FfdheGroup;
use rustls::{Error, NamedGroup, ProtocolVersion};

use crate::INVALID_KEY_SHARE;

pub(crate) const MLKEM768_ENCAPSULATION_KEY_LEN: usize = 1184;
pub(crate) const MLKEM768_CIPHERTEXT_LEN: usize = 1088;

pub(crate) static MLKEM768: &dyn SupportedKxGroup = &MlKem768Group;

type EncapsulationKey = ml_kem::EncapsulationKey<MlKem768Params>;
type DecapsulationKey = ml_kem::DecapsulationKey<MlKem768Params>;

#[derive(Debug)]
struct MlKem768Group;

impl SupportedKxGroup for MlKem768Group {
    fn start(&self) -> Result<Box<dyn ActiveKeyExchange>, Error> {
        let (decaps_key, encaps_key) = MlKem768Params::generate_keypair();
        let encaps_key_bytes = encaps_key.to_bytes().to_vec();

        Ok(Box::new(ActiveMlKem {
            decaps_key: Box::new(decaps_key),
            encaps_key_bytes,
        }))
    }

    fn start_and_complete(
        &self,
        client_share: &[u8],
    ) -> Result<CompletedKeyExchange, Error> {
        if client_share.len() != MLKEM768_ENCAPSULATION_KEY_LEN {
            return Err(INVALID_KEY_SHARE);
        }
        let encaps_key = EncapsulationKey::new_from_slice(client_share)
            .map_err(|_| INVALID_KEY_SHARE)?;
        let (ciphertext, shared_secret) = encaps_key.encapsulate();

        Ok(CompletedKeyExchange {
            group: self.name(),
            pub_key: ciphertext.to_vec(),
            secret: SharedSecret::from(shared_secret.as_slice()),
        })
    }

    fn ffdhe_group(&self) -> Option<FfdheGroup<'static>> {
        None
    }

    fn name(&self) -> NamedGroup {
        NamedGroup::MLKEM768
    }

    fn usable_for_version(&self, version: ProtocolVersion) -> bool {
        version == ProtocolVersion::TLSv1_3
    }
}

struct ActiveMlKem {
    decaps_key: Box<DecapsulationKey>,
    encaps_key_bytes: Vec<u8>,
}

impl ActiveKeyExchange for ActiveMlKem {
    fn complete(
        self: Box<Self>,
        peer_share: &[u8],
    ) -> Result<SharedSecret, Error> {
        let ciphertext: ml_kem::Ciphertext<MlKem768Params> =
            peer_share.try_into().map_err(|_| INVALID_KEY_SHARE)?;
        let shared_secret = self.decaps_key.decapsulate(&ciphertext);
        Ok(SharedSecret::from(shared_secret.as_slice()))
    }

    fn pub_key(&self) -> &[u8] {
        &self.encaps_key_bytes
    }

    fn ffdhe_group(&self) -> Option<FfdheGroup<'static>> {
        None
    }

    fn group(&self) -> NamedGroup {
        NamedGroup::MLKEM768
    }
}
