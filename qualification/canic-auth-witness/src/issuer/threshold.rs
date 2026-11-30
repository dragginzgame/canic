//! Application-operator-approved key bootstrap and rotation for the installed signer witness.
use super::{Digest, Ed25519Key, Principal, Refusal, STATE, Sha256, State, api};
use canic::auth::issuer::{ThresholdKey, engine::SigningInput};
use ic_platform_runtime::schnorr;

thread_local! { static VERIFIED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }

pub(crate) fn install_operator(input: &[u8]) {
    let operator = Principal::try_from_slice(input).expect("installed signing policy operator");
    assert!(operator != Principal::anonymous() && operator != Principal::management_canister());
    STATE.with_borrow_mut(|state| state.as_mut().expect("open issuer").operator = Some(operator));
}

fn require_operator() -> Result<(), &'static str> {
    STATE
        .with_borrow(|slot| slot.as_ref().and_then(|s| s.operator))
        .filter(|operator| *operator == api::caller())
        .map(|_| ())
        .ok_or("issuer policy operator required")
}

pub(super) fn ready(s: &State) -> Result<(), Refusal> {
    if s.key.is_some() && VERIFIED.get() {
        Ok(())
    } else {
        Err(Refusal::Unavailable)
    }
}

// expected is the current generation (zero before initialization).
#[canic::update(guard = require_operator)]
async fn select_threshold_key(
    (expected, name, maximum_fee): (u64, String, u128),
) -> Result<[u8; 32], Refusal> {
    let original = STATE.with_borrow(|state| state.as_ref().and_then(|s| s.key.clone()));
    if original.is_some() && !VERIFIED.get() {
        return Err(Refusal::Unavailable);
    }
    if original.as_ref().map_or(0, |k| k.generation) != expected
        || name.is_empty()
        || name.len() > 255
    {
        return Err(Refusal::Conflict);
    }
    let generation = expected.checked_add(1).ok_or(Refusal::Capacity)?;
    let public_key = schnorr::ed25519_public_key(&name, ThresholdKey::path(generation))
        .await
        .map_err(|_| Refusal::Unavailable)?;
    let key = ThresholdKey {
        service: api::canister_self(),
        name,
        generation,
        public_key,
        maximum_fee,
    };
    STATE.with_borrow_mut(|state| {
        let s = state.as_mut().ok_or(Refusal::Unavailable)?;
        if s.key != original {
            return Err(Refusal::Conflict);
        }
        let mut authority = s.authority;
        authority.generation = generation;
        authority.key_binding_id = Ed25519Key::new(public_key)
            .map_err(|_| Refusal::Denied)?
            .binding();
        key.verify(api::canister_self(), authority, public_key)?;
        s.authority = authority;
        s.key = Some(key);
        VERIFIED.set(true);
        Ok(public_key)
    })
}

#[canic::update(guard = require_operator)]
async fn reopen_threshold_key() -> Result<[u8; 32], Refusal> {
    let key = STATE
        .with_borrow(|slot| slot.as_ref().and_then(|s| s.key.clone()))
        .ok_or(Refusal::Unavailable)?;
    let public_key = schnorr::ed25519_public_key(&key.name, ThresholdKey::path(key.generation))
        .await
        .map_err(|_| Refusal::Unavailable)?;
    STATE.with_borrow(|slot| {
        let s = slot.as_ref().ok_or(Refusal::Unavailable)?;
        if s.key.as_ref() != Some(&key) {
            return Err(Refusal::Conflict);
        }
        key.verify(api::canister_self(), s.authority, public_key)?;
        VERIFIED.set(true);
        Ok(public_key)
    })
}

pub(super) async fn sign(input: &SigningInput) -> Result<([u8; 32], [u8; 64]), Refusal> {
    let key = STATE
        .with_borrow(|slot| slot.as_ref().and_then(|s| s.key.clone()))
        .ok_or(Refusal::Unavailable)?;
    let signature = schnorr::sign_ed25519(
        &key.name,
        ThresholdKey::path(key.generation),
        Sha256::digest(input.claims()).to_vec(),
        key.maximum_fee,
    )
    .await
    .map_err(|error| match error {
        schnorr::Error::FeeLimit { .. } => Refusal::Capacity,
        _ => Refusal::Unavailable,
    })?;
    Ok((key.public_key, signature))
}
