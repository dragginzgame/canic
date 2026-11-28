//! Bounded application contracts for the standalone profile demo.
#![forbid(unsafe_code)]
use serde::{Deserialize, Serialize};

/// Update a caller-owned profile with optimistic revision checking.
pub const PUT: u64 = 1;
/// Read the caller's private profile.
pub const GET: u64 = 2;
/// Read public application readiness and fixed budgets.
pub const INFO: u64 = 3;
/// Read the entry's immutable worker route (query or replicated resolution).
pub const ROUTE: u64 = 4;
/// Bind an entry to one worker, once, under controller authority.
pub const BIND: u64 = 5;
/// Ask the entry to check its worker using one bounded direct call.
pub const CHECK: u64 = 6;
/// Maximum admitted profiles in this demo.
pub const MAX_PROFILES: u64 = 16;
/// Maximum UTF-8 display-name bytes.
pub const MAX_NAME_BYTES: usize = 128;
/// Complete Wire frame and decoding ceilings.
pub const LIMITS: ic_wire::Limits = ic_wire::Limits {
    bytes: 4096,
    allocation: 32768,
    nodes: 512,
    depth: 12,
};

/// One idempotent revision transition. New registrations use revision zero.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Put {
    /// Application-supplied nonzero identity, immutable after registration.
    pub user_id: u64,
    /// Current revision, or zero for a new profile.
    pub expected_revision: u64,
    /// Nonempty display name, at most 128 UTF-8 bytes.
    pub display_name: String,
}

/// Caller-owned private application state.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Profile {
    /// Immutable application identity.
    pub user_id: u64,
    /// Original authenticated IC caller's principal bytes.
    pub owner: Vec<u8>,
    /// Monotonically increasing application revision, starting at one.
    pub revision: u64,
    /// Private display name.
    pub display_name: String,
}

/// Typed refusals; none authorizes changing caller identity or retrying new work.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum ProfileError {
    /// Anonymous callers cannot use private operations.
    Unauthenticated,
    /// The target user ID belongs to another caller.
    Forbidden,
    /// A caller's immutable user mapping already names a different ID.
    AlreadyRegistered,
    /// No profile exists for the requested identity.
    NotFound,
    /// The request's name or identity is outside application bounds.
    InvalidInput,
    /// The current revision does not admit this transition or its exact replay.
    RevisionConflict,
    /// The configured profile limit is occupied.
    Capacity,
}

/// Result of an authenticated application operation.
pub type ProfileResult = Result<Profile, ProfileError>;

/// Public readiness only; it does not expose private profile contents or activity.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Info {
    /// Observable executable identity for the preservation rehearsal.
    pub executable: String,
    /// True only after storage admission and strict application-store opening.
    pub ready: bool,
    /// Fixed application record limit.
    pub profile_limit: u64,
    /// Physical stable-memory ceiling in 64 KiB pages, including Storage controls.
    pub stable_page_limit: u64,
}

/// An application-owned route, not management or impersonation authority.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Route {
    /// Canonical text principal of the worker. Clients keep their own identity.
    pub worker: String,
}

/// Entry routing and observation failures; none permits silently choosing another worker.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum RouteError {
    /// The controller has not bound this entry yet.
    Unbound,
    /// Binding and active checks require a current controller.
    Forbidden,
    /// An existing binding cannot be replaced.
    Conflict,
    /// Not a valid worker principal, or the entry itself.
    InvalidWorker,
    /// The direct call did not return an admitted response; worker health is unknown.
    Unavailable,
    /// Returned bytes did not satisfy the worker protocol.
    InvalidReply,
    /// One active check already occupies this entry's observation slot.
    Busy,
}

/// Immutable binding or explicit refusal.
pub type RouteResult = Result<Route, RouteError>;

/// A point-in-time worker response obtained by the entry through a direct call.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct WorkerCheck {
    /// Exact bound route checked by this call.
    pub route: Route,
    /// Worker-reported readiness; this is not a management or module attestation.
    pub info: Info,
}

/// Direct observation or explicit unknown result.
pub type CheckResult = Result<WorkerCheck, RouteError>;

/// Replicated worker readiness observation shared by the entry and worker.
pub struct Probe;
impl canic::method::Contract for Probe {
    const NAME: &'static str = "probe";
    const ID: u64 = INFO;
    const REQUEST: ic_wire::Limits = LIMITS;
    const REPLY: ic_wire::Limits = LIMITS;
    type Input = ();
    type Output = Info;
}

/// Wire contract for the `route` endpoint.
pub struct ReadRoute;
impl canic::method::Contract for ReadRoute {
    const NAME: &'static str = "route";
    const ID: u64 = ROUTE;
    const REQUEST: canic::method::wire::Limits = LIMITS;
    type Input = ();
    type Output = RouteResult;
}

/// Wire contract for the `resolve` endpoint.
pub struct Resolve;
impl canic::method::Contract for Resolve {
    const NAME: &'static str = "resolve";
    const ID: u64 = ROUTE;
    const REQUEST: canic::method::wire::Limits = LIMITS;
    type Input = ();
    type Output = RouteResult;
}

/// Wire contract for the `bind` endpoint.
pub struct Bind;
impl canic::method::Contract for Bind {
    const NAME: &'static str = "bind";
    const ID: u64 = BIND;
    const REQUEST: canic::method::wire::Limits = LIMITS;
    type Input = Route;
    type Output = RouteResult;
}

/// Wire contract for the `check` endpoint.
pub struct Check;
impl canic::method::Contract for Check {
    const NAME: &'static str = "check";
    const ID: u64 = CHECK;
    const REQUEST: canic::method::wire::Limits = LIMITS;
    type Input = ();
    type Output = CheckResult;
}
