//! Application-owned test signer. The stable witness checkpoints its issuer state and key binding.
use crate::{IssuerObservation, audience};
use canic::auth::issuer::{Issue, Logout, Lookup, Preparation, Refusal, Renew, Revoked, Status};
use ic_auth::{
    issuer_memory::{IssuerAuthority, IssuerConfig, IssuerPolicy, IssuerSigning, MemoryIssuer},
    verification::Ed25519Key,
};
use ic_auth_protocol_types::{DelegatedRoleGrant, Principal};
#[cfg(not(feature = "threshold-issuer"))]
use ic_platform_crypto::ed25519::{Signer, SigningKey};
#[cfg(feature = "threshold-issuer")]
mod threshold;
use ic_platform_runtime::{self as runtime, system as api};
use sha2::{Digest, Sha256};
use std::cell::RefCell;
#[cfg(feature = "threshold-issuer")]
pub(crate) use threshold::install_operator;

const SECOND: u64 = 1_000_000_000;
const POLICY: IssuerPolicy = IssuerPolicy {
    ext: None,
    login_ttl_ns: 300 * SECOND,
    proof_ttl_ns: 60 * SECOND,
    receipt_timeout_ns: 30 * SECOND,
    reconciliation_retention_ns: 60 * SECOND,
};
struct State {
    engine: Engine,
    account: Principal,
    authority: IssuerAuthority,
    #[cfg(not(feature = "threshold-issuer"))]
    signer: SigningKey,
    #[cfg(feature = "threshold-issuer")]
    key: Option<canic::auth::issuer::ThresholdKey>,
    #[cfg(feature = "threshold-issuer")]
    operator: Option<Principal>,
    allowed: bool,
    signatures: u32,
    reply_fault: bool,
}

impl State {
    fn engine(&self) -> &MemoryIssuer {
        self.engine.as_ref()
    }
}
thread_local! { static STATE: RefCell<Option<State>> = const { RefCell::new(None) }; }

fn config() -> IssuerConfig {
    IssuerConfig {
        audience: audience(),
        issuer: api::canister_self(),
        max_logins: if cfg!(any(feature = "profile", feature = "threshold-issuer")) {
            5
        } else {
            2
        },
        max_operations: if cfg!(any(feature = "profile", feature = "threshold-issuer")) {
            8
        } else {
            4
        },
        max_operations_per_account: 4,
        // Replacement retains revoked login evidence; it does not reclaim its slot.
        max_devices_per_account: if cfg!(any(feature = "profile", feature = "threshold-issuer")) {
            3
        } else {
            2
        },
        max_result_bytes: 16384,
        issuance_burst: 8,
        issuance_refill_interval_ns: SECOND,
    }
}

type Engine = canic::auth::issuer::StableIssuer;

fn initialize(engine: Engine) {
    let now = api::time();
    #[cfg(not(feature = "threshold-issuer"))]
    let signer = SigningKey::from_bytes(&[7; 32]);
    STATE.with_borrow_mut(|state| {
        *state = Some(State {
            engine,
            account: if cfg!(feature = "profile") {
                ic_auth::verification::browser_principal(
                    &ic_platform_crypto::ed25519::SigningKey::from_bytes(&[8; 32])
                        .verifying_key()
                        .to_bytes(),
                )
            } else {
                Principal::self_authenticating(b"canic-auth-account")
            },
            authority: IssuerAuthority {
                signing: IssuerSigning::Ed25519,
                generation: 1,
                #[cfg(feature = "threshold-issuer")]
                key_binding_id: [0; 32],
                #[cfg(not(feature = "threshold-issuer"))]
                key_binding_id: Ed25519Key::new(signer.verifying_key().to_bytes())
                    .unwrap()
                    .binding(),
                expires_at_ns: now + 600 * SECOND,
            },
            #[cfg(not(feature = "threshold-issuer"))]
            signer,
            #[cfg(feature = "threshold-issuer")]
            key: None,
            #[cfg(feature = "threshold-issuer")]
            operator: None,
            allowed: true,
            signatures: 0,
            reply_fault: false,
        })
    });
}

// Fixture controls require an initialized or reopened issuer.
pub(crate) fn control(command: u8) -> bool {
    STATE.with_borrow_mut(|state| {
        let Some(s) = state else {
            return false;
        };
        // The caller is already checked by the shared installation-owned fixture control.
        match command {
            6 => s.reply_fault = true,
            7 => s.reply_fault = false,
            8 => s.allowed = false,
            9 => {
                s.engine.state().prune(api::time(), 32).unwrap();
            }
            #[cfg(not(feature = "threshold-issuer"))]
            10 if s.authority.generation == 1 => {
                s.signer = SigningKey::from_bytes(&[17; 32]);
                s.authority.key_binding_id = Ed25519Key::new(s.signer.verifying_key().to_bytes())
                    .unwrap()
                    .binding();
                s.authority.generation = 2;
            }
            _ => return false,
        }
        true
    })
}

fn known_account(primary: Principal, account: Principal) -> bool {
    account == primary
        || (cfg!(feature = "profile")
            && account
                == ic_auth::verification::browser_principal(
                    &ic_platform_crypto::ed25519::SigningKey::from_bytes(&[10; 32])
                        .verifying_key()
                        .to_bytes(),
                ))
}

fn permit(
    primary: Principal,
    allowed: bool,
    account: Principal,
    grants: &[DelegatedRoleGrant],
) -> Result<(), Refusal> {
    if !allowed
        || !known_account(primary, account)
        || grants.len() != 1
        || grants[0].target.as_str() != "user"
        || grants[0].scopes.is_empty()
        || grants[0].scopes.iter().any(|scope| {
            scope.as_str() != "read" && !(cfg!(feature = "profile") && scope.as_str() == "write")
        })
    {
        return Err(Refusal::Denied);
    }
    Ok(())
}

mod checkpoint;

#[cfg(feature = "session-mount")]
pub(crate) use checkpoint::seal;
pub(crate) use checkpoint::{HOST_KEY, KEY, open};

async fn issue(caller: Principal, input: Issue, now: u64) -> Result<Status, Refusal> {
    let preparation = STATE.with_borrow_mut(|state| {
        let s = state.as_mut().ok_or(Refusal::Unavailable)?;
        #[cfg(feature = "threshold-issuer")]
        threshold::ready(s)?;
        input.prepare(
            s.engine.state(),
            caller,
            POLICY,
            s.authority,
            now,
            |account, grants| permit(s.account, s.allowed, account, grants),
        )
    })?;
    finish::<{ canic::auth::issuer::ISSUE }>(preparation).await
}

async fn renew(caller: Principal, input: Renew, now: u64) -> Result<Status, Refusal> {
    let preparation = STATE.with_borrow_mut(|state| {
        let s = state.as_mut().ok_or(Refusal::Unavailable)?;
        #[cfg(feature = "threshold-issuer")]
        threshold::ready(s)?;
        input.prepare(
            s.engine.state(),
            caller,
            s.authority,
            now,
            |account, grants| permit(s.account, s.allowed, account, grants),
        )
    })?;
    finish::<{ canic::auth::issuer::RENEW }>(preparation).await
}

async fn finish<const ID: u64>(preparation: Preparation) -> Result<Status, Refusal> {
    let ticket = match preparation {
        Preparation::Fresh(ticket) => ticket,
        Preparation::Retained(status) => return Ok(*status),
    };
    // Reservation and outgoing entropy call commit together before any signing.
    // Duplicate or abandoned work is lookup-only, including after a callback trap.
    let randomness = canic::entropy::fresh(300)
        .await
        .map_err(|_| Refusal::Unavailable)?;
    let nonce: [u8; 16] = randomness[..16].try_into().unwrap();
    let signing = STATE.with_borrow_mut(|state| {
        let s = state.as_mut().ok_or(Refusal::Unavailable)?;
        let now = api::time();
        canic::auth::issuer::prepare_signature(
            s.engine.state(),
            ticket,
            s.authority,
            nonce,
            now,
            |intent| {
                permit(s.account, s.allowed, ticket.account(), intent.grants)?;
                let mut commitment = Sha256::new();
                commitment.update(b"canic-issuer-witness-approved");
                commitment.update(ticket.operation_id());
                commitment.update(nonce);
                Ok(commitment.finalize().into())
            },
        )
    })?;
    #[cfg(feature = "threshold-issuer")]
    let (public, signature) = threshold::sign(&signing).await?;
    STATE.with_borrow_mut(|state| {
        let s = state.as_mut().ok_or(Refusal::Unavailable)?;
        #[cfg(not(feature = "threshold-issuer"))]
        let (public, signature) = (
            s.signer.verifying_key().to_bytes(),
            s.signer.sign(&Sha256::digest(signing.claims())).to_bytes(),
        );
        canic::auth::issuer::complete_ed25519(
            s.engine.state(),
            &signing,
            s.authority,
            public,
            signature,
            api::time(),
            |account, grants| permit(s.account, s.allowed, account, grants),
        )?;
        s.signatures += 1;
        let result = Status::from_ed25519(s.engine().reconcile(
            ticket.account(),
            ticket.epoch(),
            ticket.operation_id(),
        )?)
        .expect("completed local signing result");
        crate::frames::reply_fault::<ID>(s.reply_fault);
        Ok(result)
    })
}

fn reconcile(caller: Principal, input: Lookup, _: u64) -> Result<Status, Refusal> {
    STATE.with_borrow(|state| {
        let s = state.as_ref().ok_or(Refusal::Unavailable)?;
        input.reconcile(s.engine(), caller, |account| {
            known_account(s.account, account)
        })
    })
}

#[allow(clippy::needless_pass_by_value)]
fn logout(caller: Principal, input: Logout, now: u64) -> Result<Revoked, Refusal> {
    STATE.with_borrow_mut(|state| {
        let s = state.as_mut().ok_or(Refusal::Unavailable)?;
        let result = input.revoke(s.engine.state(), caller, now)?;
        crate::frames::reply_fault::<{ canic::auth::issuer::LOGOUT }>(s.reply_fault);
        Ok(result)
    })
}

canic::mount_auth_issuer_endpoints! {
    issue = issue,
    renew = renew,
    reconcile = reconcile,
    logout = logout,
}

/// Read the issuer witness's retained observations.
#[runtime::query(
    runtime = runtime,
    guard = lifecycle_guard,
    decode = crate::frames::decode_observe,
    max_bytes = 2097152,
    on_error = endpoint_error,
    name = "observe_issuer",
    encode = crate::frames::encode_observe::<IssuerObservation>,
)]
fn observe_issuer((): ()) -> IssuerObservation {
    STATE.with_borrow(|state| match state {
        None => IssuerObservation {
            present: false,
            signatures: 0,
            operations: 0,
            logins: 0,
            epoch: 0,
        },
        Some(s) => IssuerObservation {
            present: true,
            signatures: s.signatures,
            operations: s.engine().usage().operations,
            logins: s.engine().usage().logins,
            epoch: s.engine().epoch(),
        },
    })
}

fn endpoint_error(error: impl std::fmt::Debug) -> ! {
    ic_platform_runtime::system::trap(&format!("endpoint refused: {error:?}"))
}

/// The IC admits lifecycle calls. The declared argument budget still applies.
fn lifecycle_guard() -> Result<(), std::convert::Infallible> {
    Ok(())
}
