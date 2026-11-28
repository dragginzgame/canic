//! Optional embedded Blob endpoint mounting. The application supplies a synchronous
//! Service handler, one Storage bootstrap and explicit lifecycle hooks. This module
//! owns no grant rules, catalog, service instance, timer or activation policy.
//!
//! Ingress handlers receive the actual caller unchanged. Only an application's
//! separately authorized local catalog operation may use its application authority.

#[doc(hidden)]
pub mod endpoint;

/// The independent supplier; its DTOs and Service retain their original identities.
pub use ic_blob_storage as supplier;

use ic_platform_types::Principal;
use ic_storage::{Memory, RuntimeMemory};
use supplier::{
    local::persistence::{OpenError, Service},
    protocol::Installation,
};

impl crate::metrics::store::Source for supplier::metrics::MetricsStorage {
    type Storage = Self;
}

/// Attach a service to the application-granted lease with this canister’s selected diagnostics.
/// Supply installation settings only on fresh install. Reopen uses the existing record.
/// The application owns the service and its maintenance admission.
///
/// # Errors
/// Propagates the supplier's create or reopen refusal.
/// # Panics
/// Backing memory failures trap the lifecycle message.
pub fn open_service<M: Memory>(
    memory: RuntimeMemory<M>,
    installation: Principal,
    fresh: Option<Installation>,
) -> Result<Service<M>, OpenError> {
    let metrics = crate::metrics::store::open::<supplier::metrics::MetricsStorage>();
    let service = match fresh {
        Some(input) => Service::create_with_metrics(memory, installation, input, metrics),
        None => Service::open_with_metrics(memory, installation, metrics),
    }?;
    Ok(service.with_logging(crate::logging::record))
}

/// Typed Blob transport shared with standalone Blob clients.
pub use ic_blob_storage_wire as transport;
pub use transport::{MANAGEMENT, QUERY, RPC_LIMITS, UPDATE};

/// Adapt the supplier's captured-caller management state to a generic upgrade hook.
#[doc(hidden)]
pub fn upgrade_hook(
    input: crate::lifecycle::upgrade::Request,
    execute: impl FnOnce(
        Principal,
        supplier::protocol::Command,
        u64,
    ) -> Result<supplier::protocol::Outcome, supplier::local::Error>,
    inspect: impl Fn(Principal) -> Result<supplier::protocol::ManagementView, supplier::local::Error>,
) -> Option<crate::lifecycle::upgrade::Progress> {
    use crate::lifecycle::upgrade::{Admission, Progress, Request};
    use ic_platform_runtime::system;
    use supplier::protocol::Command;
    let caller = system::caller();
    let read = || {
        let view = inspect(caller).ok()?;
        let child = system::canister_self();
        if view.installation != child
            || view.configuration.application != child
            || view.configuration.manager != caller
        {
            return None;
        }
        let mut view = view;
        let admission = if view.maintenance.active {
            Admission::Active
        } else {
            Admission::Prepared
        };
        view.maintenance.active = false;
        let evidence = crate::wire::encode(&view, ic_wire::Encoding::Payload, RPC_LIMITS)
            .expect("bounded Blob management evidence");
        Some(Progress {
            attempt: view.maintenance.attempt,
            admission,
            evidence: ic_wire::Bytes::new(evidence).expect("Blob custody fits hook reply"),
        })
    };
    let current = read()?;
    let (command, attempt, expected) = match input {
        Request::Observe => return Some(current),
        Request::Prepare(attempt) if attempt != 0 => {
            if current.attempt == attempt && current.admission == Admission::Prepared {
                return Some(current);
            }
            if current.admission != Admission::Active
                || current.attempt.checked_add(1) != Some(attempt)
            {
                return None;
            }
            (Command::Drain(attempt), attempt, Admission::Prepared)
        }
        Request::Finish { attempt, evidence }
            if attempt != 0 && current.attempt == attempt && current.evidence == evidence =>
        {
            if current.admission == Admission::Active {
                return Some(current);
            }
            (Command::Activate(attempt), attempt, Admission::Active)
        }
        _ => return None,
    };
    execute(caller, command, system::time()).ok()?;
    let observed = read().expect("Blob management custody after accepted command");
    assert_eq!(
        (observed.attempt, observed.admission),
        (attempt, expected),
        "Blob maintenance result"
    );
    Some(observed)
}

/// Mount the three Blob methods and two managed upgrade hooks with synchronous handlers.
///
/// Handlers receive `(captured_caller, command, captured_time)`,
/// `(captured_caller, inspection)` and `(captured_caller)` respectively. They call
/// the same local Service. No client DTO contains an authority principal.
/// Decode and encode failure trap; a synchronous handler's mutations therefore
/// share the IC message rollback boundary with its reply. No lifecycle is mounted.
///
/// ```ignore
/// canic::mount_blob_endpoints! {
///     execute = crate::execute_blob,
///     inspect = crate::inspect_blob,
///     management = crate::inspect_blob_management,
/// }
/// ```
// Rustfmt 1.100 repeatedly reindents multiline attributes in this macro body.
#[rustfmt::skip]
#[macro_export]
macro_rules! mount_blob_endpoints {
    (execute = $execute:path, inspect = $inspect:path, management = $management:path $(,)?) => {
        $crate::__canic_report_mount!("canic:module:blob");
        const _: () = {
            use $crate::lifecycle::upgrade::{Request, Progress};
            fn handle(input: Request) -> Option<Progress> {
                $crate::blob::upgrade_hook(input, $execute, $management)
            }
            $crate::mount_upgrade_hooks!(prepare = handle, finish = handle);
        };
        const _: () = {
            use endpoint::api;
            use $crate::__private::runtime;
            use $crate::blob::{
                endpoint, transport::{Contract, Update},
                supplier::{
                    local::Error,
                    protocol::{Command, Outcome},
                },
            };

            const _: () = assert!(Update::REQUEST_LIMITS.bytes == 65536);
            $crate::__canic_builtin! {
                blob, Update::ID, (Update::REQUEST_LIMITS, Update::RESPONSE_LIMITS), runtime::update, "canic_blob_update", (
                    runtime = runtime,
                    guard = endpoint::admit_contract::<Update>,
                    decode = Update::decode_request,
                    max_bytes = 65536,
                    on_error = endpoint::fail,
                    encode = endpoint::encode_response::<Update>,
                ),
                [] fn __canic_blob_update(input: Command) -> Result<Outcome, Error> {
                    $execute(api::caller(), input, api::time())
                }
            }
        };
        const _: () = {
            use endpoint::api;
            use $crate::__private::runtime;
            use $crate::blob::{
                endpoint, transport::{Contract, Query},
                supplier::{
                    local::Error,
                    protocol::{Inspection, Observation},
                },
            };

            const _: () = assert!(Query::REQUEST_LIMITS.bytes == 65536);
            $crate::__canic_builtin! {
                blob, Query::ID, (Query::REQUEST_LIMITS, Query::RESPONSE_LIMITS), runtime::query, "canic_blob_query", (
                    runtime = runtime,
                    guard = endpoint::admit_contract::<Query>,
                    decode = Query::decode_request,
                    max_bytes = 65536,
                    on_error = endpoint::fail,
                    encode = endpoint::encode_response::<Query>,
                ),
                [] fn __canic_blob_query(input: Inspection) -> Result<Observation, Error> {
                    $inspect(api::caller(), input)
                }
            }
        };
        const _: () = {
            use endpoint::api;
            use $crate::__private::runtime;
            use $crate::blob::{
                endpoint, transport::{Contract, Management},
                supplier::{local::Error, protocol::ManagementView},
            };

            const _: () = assert!(Management::REQUEST_LIMITS.bytes == 65536);
            $crate::__canic_builtin! {
                blob, Management::ID, (Management::REQUEST_LIMITS, Management::RESPONSE_LIMITS), runtime::update, "canic_blob_management", (
                    runtime = runtime,
                    guard = endpoint::admit_contract::<Management>,
                    decode = Management::decode_request,
                    max_bytes = 65536,
                    on_error = endpoint::fail,
                    encode = endpoint::encode_response::<Management>,
                ),
                [] fn __canic_blob_management((): ()) -> Result<ManagementView, Error> {
                    $management(api::caller())
                }
            }
        };
    };
}
