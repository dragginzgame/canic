//! Public custody record for a canister-scoped IC threshold Ed25519 signer.
use super::{Refusal, engine::IssuerAuthority};
use ic_auth_protocol_types::Principal;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Persist with the application's issuer checkpoint. Only public material is retained.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ThresholdKey {
    /// Principal used by the IC for implicit caller derivation.
    pub service: Principal,
    /// IC chain-key name.
    pub name: String,
    /// Authority generation selecting the derivation path.
    pub generation: u64,
    /// Public key obtained from the management canister.
    pub public_key: [u8; 32],
    /// Operator-approved maximum cycle attachment for one signature.
    pub maximum_fee: u128,
}

impl ThresholdKey {
    /// Canic browser issuer derivation, distinct per canister and generation.
    #[must_use]
    pub fn path(generation: u64) -> Vec<Vec<u8>> {
        vec![
            b"canic/browser-issuer/v1".to_vec(),
            generation.to_be_bytes().to_vec(),
        ]
    }

    /// Compare a reopened or newly derived key with the protected Auth authority.
    /// # Errors
    /// Refuses a different canister, generation, key or signing mechanism.
    pub fn verify(
        &self,
        service: Principal,
        authority: IssuerAuthority,
        derived: [u8; 32],
    ) -> Result<(), Refusal> {
        let binding: [u8; 32] = Sha256::digest(derived).into();
        if self.service != service
            || self.generation == 0
            || self.name.is_empty()
            || self.name.len() > 255
            || self.generation != authority.generation
            || self.public_key != derived
            || binding != authority.key_binding_id
            || authority.signing != super::engine::IssuerSigning::Ed25519
            || ic_platform::ed25519::VerifyingKey::from_bytes(&derived)
                .map_or(true, |key| key.is_weak())
        {
            return Err(Refusal::Denied);
        }
        Ok(())
    }
}
