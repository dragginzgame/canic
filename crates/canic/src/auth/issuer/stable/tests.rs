use super::{Refusal, verify_signature};
use ic_platform::ed25519::{Signer, SigningKey};
use sha2::{Digest, Sha256};

#[test]
fn verify_the_dispatched_claims_under_the_retained_key_binding() {
    let signer = SigningKey::from_bytes(&[4; 32]);
    let key = signer.verifying_key().to_bytes();
    let binding = Sha256::digest(key).into();
    let claims = b"dispatched claims";
    let signature = signer.sign(&Sha256::digest(claims)).to_bytes();
    assert_eq!(verify_signature(claims, binding, key, signature), Ok(()));
    let other = SigningKey::from_bytes(&[8; 32]);
    let other_proof = other.sign(&Sha256::digest(claims)).to_bytes();
    assert_eq!(
        verify_signature(
            claims,
            binding,
            other.verifying_key().to_bytes(),
            other_proof
        ),
        Err(Refusal::Denied)
    );
    assert_eq!(
        verify_signature(claims, binding, key, other_proof),
        Err(Refusal::Denied)
    );
    assert_eq!(
        verify_signature(b"different claims", binding, key, signature),
        Err(Refusal::Denied)
    );
}

#[test]
fn threshold_reopen_requires_the_original_service_and_key_authority() {
    use crate::auth::issuer::{
        ThresholdKey,
        engine::{IssuerAuthority, IssuerSigning},
    };
    use ic_auth_protocol_types::Principal;
    let public = SigningKey::from_bytes(&[42; 32]).verifying_key().to_bytes();
    let service = Principal::from_slice(&[1]);
    let key = ThresholdKey {
        service,
        name: "test_key_1".into(),
        generation: 2,
        public_key: public,
        maximum_fee: 99,
    };
    let authority = IssuerAuthority {
        signing: IssuerSigning::Ed25519,
        generation: 2,
        key_binding_id: Sha256::digest(public).into(),
        expires_at_ns: 100,
    };
    assert_eq!(key.verify(service, authority, public), Ok(()));
    assert_eq!(
        key.verify(Principal::from_slice(&[2]), authority, public),
        Err(Refusal::Denied)
    );
    assert_eq!(
        key.verify(
            service,
            IssuerAuthority {
                generation: 1,
                ..authority
            },
            public
        ),
        Err(Refusal::Denied)
    );
    assert_eq!(
        key.verify(
            service,
            IssuerAuthority {
                key_binding_id: [0; 32],
                ..authority
            },
            public
        ),
        Err(Refusal::Denied)
    );
    assert_eq!(
        key.verify(service, authority, [0; 32]),
        Err(Refusal::Denied)
    );
    assert_ne!(ThresholdKey::path(2), ThresholdKey::path(1));
}
