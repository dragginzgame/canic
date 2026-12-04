//! Qualification client and locally pinned receiver for the Root role issuer.
use super::Principal;
use canic::{
    method::{Contract, call},
    topology::attestation::{Issue, Proof, RoleCalls, RoleMethod, RoleVerifier},
};
use ic_wire as wire;
use std::{
    cell::{Cell, OnceCell, RefCell},
    rc::Rc,
};

pub(super) const KEY: &str = "hub.rolepin.v1";
thread_local! {
    static CALLS: OnceCell<Rc<RoleCalls>> = const { OnceCell::new() };
    static VISITS: Cell<u64> = const {Cell::new(0)};
    static PROOF: RefCell<Option<Proof>> = const { RefCell::new(None) };
}

pub(super) fn open(
    runtime: &ic_storage::MemoryRuntime<ic_storage::DefaultMemoryImpl>,
    initial: Option<(Principal, Vec<u8>)>,
) {
    let cell = canic::storage::cell(
        runtime,
        KEY,
        128,
        initial.map(|(root, key)| {
            ic_wire::evolution::encode_closed_core(
                &(root, wire::Bytes::<32>::new(key).expect("key size")),
                wire::Encoding::Payload,
                canic::method::LIMITS,
            )
            .unwrap()
        }),
    );
    let (root, pin): (Principal, wire::Bytes<32>) = ic_wire::evolution::decode_projected(
        cell.get(),
        wire::Encoding::Payload,
        canic::method::LIMITS,
        |record, context| {
            record
                .extensions
                .visit(context, |_, _| Err(ic_wire::Error::Trailing))?;
            Ok(record.core)
        },
    )
    .expect("retained issuer binding");
    CALLS.with(|slot| assert!(slot.set(canic::topology::attach_role_calls(root)).is_ok()));
    if !pin.as_slice().is_empty() {
        let verifier = RoleVerifier::new(root, pin.as_slice()).expect("valid issuer pin");
        verifier.attach().unwrap();
    }
}

#[canic::update(guard = canic::guard::require_controller)]
async fn renew_role((issuer, receiver): (Principal, Principal)) -> Result<u64, String> {
    let proof = call::<Issue>(issuer, 5, &receiver)
        .await
        .map_err(|_| "issuer unavailable")?
        .map_err(|e| e.to_string())?;
    let expiry = proof.0.expiry()?;
    PROOF.set(Some(proof));
    Ok(expiry)
}

struct Use;
impl Contract for Use {
    const NAME: &'static str = "use_role";
    const ID: u64 = wire::method_id(Self::NAME);
    type Input = Proof;
    type Output = Result<(), String>;
}

#[canic::update(contract = Use)]
fn use_role(proof: Proof) -> Result<(), String> {
    canic::guard::require_role::<Visit>(&proof).map_err(String::from)
}

#[canic::update(guard = canic::guard::require_controller)]
async fn present_role((receiver, copy): (Principal, Option<Proof>)) -> Result<(), String> {
    let proof = copy
        .or_else(|| PROOF.with_borrow(Clone::clone))
        .ok_or("no proof")?;
    call::<Use>(receiver, 5, &proof)
        .await
        .map_err(|_| "receiver unavailable")?
}

// Let the installed test replay a copied proof and alter its bytes.
#[canic::query(guard = canic::guard::require_controller)]
fn retained_role() -> Option<Proof> {
    PROOF.with_borrow(Clone::clone)
}

const VISIT_REQUEST: wire::Limits = wire::Limits {
    bytes: 384,
    ..canic::method::LIMITS
};
const VISIT_REPLY: wire::Limits = wire::Limits {
    bytes: 64,
    ..canic::method::LIMITS
};
struct Visit;
impl Contract for Visit {
    const NAME: &'static str = "visit";
    const ID: u64 = wire::method_id(Self::NAME);
    const REQUEST: wire::Limits = VISIT_REQUEST;
    const REPLY: wire::Limits = VISIT_REPLY;
    type Input = ();
    type Output = Result<u64, String>;
}
impl RoleMethod for Visit {
    const CANISTER_TYPES: &'static [&'static str] = &["user_shard", "hub"];
}

struct DeferredVisit;
impl Contract for DeferredVisit {
    const NAME: &'static str = "deferred_visit";
    const ID: u64 = wire::method_id(Self::NAME);
    type Input = Principal;
    type Output = Result<u64, String>;
}
impl RoleMethod for DeferredVisit {
    const CANISTER_TYPES: &'static [&'static str] = &["user_shard", "registry"];
}

// deferred_visit
// Count a visit after the held reply, subject to the original user_shard proof.
// Limits are the default Canic Wire budgets.
#[canic::update(attested_method = DeferredVisit)]
async fn deferred_visit(gate: Principal) -> Result<u64, String> {
    super::peer::hold(gate).await?;
    attestation.reauthorize()?;
    VISITS.update(|n| n + 1);
    Ok(VISITS.get())
}

const HUB: &str = "hub";

#[canic::update(canister_types = &["user_shard", HUB], limits = VISIT_REQUEST, reply_limits = VISIT_REPLY)]
fn visit() -> Result<u64, String> {
    VISITS.update(|n| n + 1);
    Ok(VISITS.get())
}

#[canic::update(guard = canic::guard::require_controller)]
async fn visit_hub() -> Result<u64, String> {
    let caller = ic_platform_runtime::system::caller();
    canic::topology::call_service::<Visit>("accounts_hub", 5, (), || {
        ic_platform_runtime::system::is_controller(&caller)
            .then_some(())
            .ok_or_else(|| "controller changed".into())
    })
    .await
    .map_err(|e| format!("{e:?}"))?
}

// visits
// Read the visit count for a caller with an attested user-shard type.
#[canic::query(attested_method = canic_directory_protocol::visits)]
fn visits() -> u64 {
    VISITS.get()
}

#[canic::update(guard = canic::guard::require_controller)]
async fn read_visits(receiver: Principal) -> Result<u64, String> {
    let calls = CALLS.with(|s| s.get().expect("installed issuer").clone());
    calls
        .call_cached::<canic_directory_protocol::visits>(receiver, 5, ())
        .await
        .map_err(|e| format!("{e:?}"))
}

#[canic::update(canister_types = &[])]
fn closed_visit() {}

// The fixture operator requests a refresh through the receiver's own authority.
#[canic::update(guard = canic::guard::require_controller)]
async fn refresh_foreign_role(source: Principal) -> Result<u64, String> {
    canic::topology::attestation::trust::refresh_role_trust(source)
        .await
        .map_err(|e| format!("{e:?}"))
}

#[canic::update(attested_method = registry_hint_contract)]
fn receive_registry_hint() -> u64 {
    VISITS.update(|n| n + 1);
    VISITS.get()
}

#[canic::attested_method(canister_types = &["registry"], name = "receive_registry_hint")]
fn registry_hint_contract() -> u64 {}

#[canic::update(guard = canic::guard::require_controller)]
async fn send_registry_hint(receiver: Principal) -> Result<u64, String> {
    let operator = ic_platform_runtime::system::caller();
    let calls = CALLS.with(|slot| slot.get().expect("installed issuer").clone());
    calls
        .call::<registry_hint_contract>(receiver, 10, (), || {
            ic_platform_runtime::system::is_controller(&operator)
                .then_some(())
                .ok_or_else(|| "controller changed".into())
        })
        .await
        .map_err(|e| format!("{e:?}"))
}

#[canic::update(attested_method = canic_directory_protocol::ledger_route)]
fn ledger_route(wallet: Principal) -> Option<Principal> {
    (wallet != Principal::anonymous())
        .then(|| {
            super::DIRECTORY.with_borrow(|i| i.as_ref()?.current()?.by_name("discovery_shard"))
        })
        .flatten()
}

thread_local! {
    static LAST_HINT: Cell<Option<Principal>> = const { Cell::new(None) };
}

#[canic::update(attested_method = canic_directory_protocol::ledger_hint)]
fn ledger_hint(wallet: Principal) {
    LAST_HINT.set(Some(wallet));
}

#[canic::query]
fn discovery_hint() -> Option<Principal> {
    LAST_HINT.get()
}
