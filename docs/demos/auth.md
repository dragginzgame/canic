# Optional Auth composition witness

Stateful fleet receivers keep their sessions and replay protection in stable
leases. After an upgrade, the receiver reopens its checkpoint and must refresh
its enrollment from Root before serving sessions. See [Stateful Auth storage](#stateful-auth-storage).

Canic mounts three receiver endpoints behind `canic`'s optional `auth` feature:

| Export | Mode | Passive contract |
| --- | --- | --- |
| `canic_establish_portable_session` | Update | `EstablishSession` (`0x415554480012`) |
| `canic_portable_session_read` | Query | `ReadSession` (`0x415554480013`) |
| `canic_logout_portable_session` | Update | `Logout` (`0x415554480014`) |

For Canic receivers, set the browser admission transport's `methodName` to
`canic_establish_portable_session`. Use the names above for direct calls and
the IC Auth passive contracts for encoding and decoding the frames.

The application supplies synchronous handlers through `mount_auth_endpoints!`.
They receive the actual ingress caller and IC time. Input credentials are
untrusted material; they cannot select enrollment, issuer keys or application
permission. Current application operations must authorize through the real Auth
receiver with protected scopes, including a fresh check after an await.
A returned session view is a receipt, not continuing authority.

Auth owns proof validation, sessions, replay, logout, throttling and enrollment
admission. Canic owns export composition and guards, Platform owns generic IC
entrypoints, and Wire owns codecs. Each direction preserves all four supplier
allowances. A bad size/header is refused before copying the body; malformed
decoding never invokes the handler. Encoding failure traps, rolling back the
whole synchronous message; ordinary Auth refusals commit applicable charges.
Mounting does not initialize an engine, enroll authorities or activate readiness.

## Hubs without a database

Enable `receiver-role` for the stable receiver lifecycle. Add `role-attestation`
for the retained service directory and verifier used by the Toko hubs.

```rust
canic::mount_receiver_lifecycle! {
    hub,
    config_key = "app.hub.config.v1",
    authority = "app",
    auth_read = "read",
}
```

Omit `auth_read` on a discovery-only hub to leave the portable session endpoints
unmounted. A private issuer callback uses
`#[canic::update(guard = canic::guard::require_issuer)]`. Its authority
comes from the actual caller and protected receiver installation. A browser session
is unnecessary. The stable receiver recovers that binding on upgrade.

Existing hubs must preserve their original authority, config key and other
allocations. For example, `reserved_keys = ["app.hub.issuer.v1"],` retains an
obsolete issuer allocation without reading it as a second source of authority.
Optional `init`, `pre_upgrade` and `post_upgrade` hooks run after receiver
initialization, sealing and reopening respectively. Failed reopen traps before
the application hook runs.

## Direct Root enrollment

The additional `auth-enrollment` feature uses the supplier engine to validate
and install a complete, authenticated Root snapshot. Root mounts `change_auth_access`, `fetch_auth_enrollment` and
`refresh_auth_receiver`. Its existing
controller guard admits explicit grant, replacement and revocation variants. The snapshot is bound to
the actual configured receiver. No controller gains browser identity or user
permission. Root retains one grant per receiver principal without a fixed receiver count. Each grant binds an immutable audience,
issuer, role and scopes. Each grant also binds an Ed25519 key and a finite deadline. Each principal
has its own snapshot revisions, challenge history and terminal revocation. Root keeps revoked grants to prevent replay.
An exact configuration retry cannot replace the grant or reenable a revoked key.

Receiver lifecycle explicitly begins refresh, acquiring IC randomness under an
already reserved 30-second receipt deadline. One consuming ticket makes one
direct Root call. Pending work stays busy after a failed call or callback trap;
only expiry permits a new attempt, whose sequence fences late replies. Complete
entry validation and canonical commitments precede supplier metadata publication
and host entry replacement in the same callback. Snapshot freshness is at most
60 seconds and cannot exceed the grant deadline. A refresh never extends an
existing session. Remote clock differences can cause conservative refusal.

The installed witness now uses this actual Root path, replacing its earlier
fixed-enrollment shortcut. On a fresh fleet, Root reopens its retained receiver authority after upgrade. Granting receiver authority requires explicit operator approval.

### Fresh installation and subsequent upgrades

Provision a fresh fleet for this cut. Version 0.277.0 retained only a first-use flag. Its receiver bindings, revocations, revisions, last accepted requests and clock observations disappeared with heap memory. The operator journal does not contain receiver pulls. Every 0.277.0 Root requires fresh provisioning, including those with an unused enrollment authority.

New Roots allocate a named stable map at installation. Each grant keeps its receiver, revision, revocation, last observed time and exact replay receipt across compatible upgrades. A missing or inconsistent record prevents reopening. Enrollment reads or writes the selected receiver by principal. Root still validates the entire grant table on upgrade and hashes it for maintenance inventory. The installed test covers 257 grants across upgrade; maximum practical fleet size depends on the cost of those whole-table operations.

For [#125](https://github.com/dragginzgame/canic/issues/125), an upgrade witness needs two enrolled receivers, one active session and one terminal revocation. Check the next revision and the retained response to a duplicate request across upgrade. Include a refused pull with a later timestamp. Root must remember that time without consuming a revision. The legacy Root refusal regression exercises this last case. [Legacy test at 377fbceb](https://github.com/dragginzgame/canic-legacy/blob/377fbceb3994c9d1f3033979ef4e4ce9e6b85801/crates/canic-auth/src/ops/enrollment/tests/root_refusal/mod.rs)

### Key replacement policy

A controller can call `change-auth-access` with the `Replace` variant to rotate a receiver’s verification key or extend its deadline, including after expiry. The approval names the exact previous grant and generation. Root preserves the receiver, issuer, audience and permissions, remembers retired keys across upgrades, and refuses replacement after revocation. An exact retry returns the recorded replacement. Replacement retries are bound to the current controller update’s digest domain.

A receiver can use an earlier snapshot through its original freshness deadline. Once it adopts the new generation, users sign in again under the current key. This also applies to expiry-only renewal. An expired receiver resumes authentication only after accepting a fresh snapshot.

### Enroll future children during placement

For [Canic #198](https://github.com/dragginzgame/canic/issues/198), the operator approves receiver authority for a declared parent–child relationship on one Root. The existing receiver install policy identifies the issuer, audience and role. The grant approval also binds the verification key, scopes and absolute time window. Each relationship requires explicit selection. Approving a hub’s children gives its grandchildren no authority.

Only future verified installations can enroll under that approval. Root binds the approved relationship to the installed child principal and creation generation using its placement and installation records. This also applies when creation uses a standby canister. An empty standby has no receiver grant. The parent receives the verified child even if its first Auth refresh fails. Enrollment stays pending and sign-in stays closed until refresh succeeds for the same installation and approval. Retrying enrollment must never allocate another child. Individually enrolled children keep their original grants.

A child enrolled through the policy follows its current key, expiry and revocation when it pulls a snapshot. Rotation requires a fresh login once the receiver adopts the replacement key. Policy revocation stops new enrollments and prevents continued trust beyond the freshness of an already issued snapshot. Revocation of one child stays terminal across policy changes. On the first sign-in the installed receiver pulls its own snapshot from Root. A failed pull leaves admission closed and can be retried after 30 seconds. The parent can use the principal returned as `EnrollmentPending`. Root reports `Assigned` after the receiver acknowledges its first snapshot. Subsequent sign-ins refresh stale snapshots on demand. Idle receivers generate no refresh traffic.

For example, select a shard in the fleet’s `receiver_policy.types` and add its Auth terms before the first placement review. Supply the actual issuer verification key and the intended Unix nanosecond window.

```toml
[apps.toko.fleets.staging.pool_auth.user_shard]
key = "<64 lowercase hexadecimal digits>"
scopes = ["read", "write"]
not_before_ns = 1796083200000000000
expires_at_ns = 1827619200000000000
```

With bootstrap complete, review the placement and Auth terms together. Apply the digest from that review with the same operator.

```sh
canic fleet placement review --app toko --fleet staging --identity toko-staging-deploy
canic fleet placement apply <digest> --app toko --fleet staging --identity toko-staging-deploy
```

The existing legacy review at `377fbceb` (below) covers audience, scope and deadline checks. Current placement additionally distinguishes a verified installation from a requested or returned allocation. The first installed acceptance cases are a shard and a keyed instance. For a repeated parent, one approval covers future children of every verified parent on the declared branch of that Root. For example, a project-to-ledger approval covers a new ledger for each verified project. The parent principal and child installation generation still come from Root’s records.

Current shard retirement verifies the `retired.wasm` module and its receipt before waiting out the role proof window and returning the empty canister to standby. Worker reset uses stop and uninstall. Both paths fence principals with retained receiver grants. Verified retirement seals the enrolled installation’s authority before the principal returns to standby. A subsequent worker installation cannot pull the retired grant.

## Approve a fleet grant

For an installed Root and Auth receiver, add an optional `auth`
table under `apps.APP.fleets.FLEET` in the existing config. It has these fields:

| Fields | Required meaning |
| --- | --- |
| `root`, `receiver` | Distinct bound Root and receiver slots with reviewed Wasms matching installed code |
| `issuer` | Application-approved issuer principal |
| `key` | Ed25519 verification public key, 64 lowercase hex digits; never a private key |
| `network_id` | Canonical Auth network identifier, 64 lowercase hex digits |
| `audience_id` | Credential audience within that network, 64 lowercase hex digits |
| `role`, `scopes` | Application role and a nonempty, sorted, unique list of application scopes |
| `not_before_ns`, `expires_at_ns` | Original finite authority window, in Unix nanoseconds |

Root must have the selected operator as its sole controller. The receiver's sole
controller defaults to Root. For an independently installed hub such as Toko's,
set `receiver_controller = "operator"` in the fleet's Auth table. This binds the
same operator principal already named in the plan. Both installed code hashes
and both exact controller sets must match before dispatch. For fleet-supplied
Root with no app Wasm path, `root_wasm` selects the reviewed file relative to
`canic.toml`. A declared app Root Wasm cannot be overridden. Roles, tree relationships and membership cannot
substitute for either check or confer application permission. Planning retains
the complete grant and exact code/network bindings without a network mutation:

```sh
canic fleet auth plan --app demo --fleet local --controller ROOT_CONTROLLER
canic fleet status CONFIGURATION_OPERATION --app demo --fleet local
# After reviewing the retained plan, submit its exact grant:
canic fleet apply CONFIGURATION_OPERATION --app demo --fleet local --identity OPERATOR_IDENTITY
```

Application lifecycle still owns the explicit receiver refresh. A successful
configuration reply establishes neither enrollment nor login readiness.
The existing journal owns all signatures and replies; changed config cannot
amend an approval. Replanning identical input returns the original operation.

After a successful configuration reply is retained, terminal revocation uses
that original grant, even if the source config has changed:

```sh
canic fleet auth plan-revocation CONFIGURATION_OPERATION --app demo --fleet local
canic fleet apply REVOCATION_OPERATION --app demo --fleet local --identity OPERATOR_IDENTITY
# Recover an interrupted call using its original signed attempt:
canic fleet reconcile CONFIGURATION_OPERATION --app demo --fleet local --identity OPERATOR_IDENTITY
```

An expired signed attempt without its reply stays blocked. Missing evidence is
not permission to re-sign or to revoke an unknown configuration through a new
path. Revocation cannot select a different grant or reopen a retired key.
Already issued snapshots remain usable only within their original freshness.

A receiver’s Auth enrollment leaves application upgrades available. A receiver
can resume an unexpired session after reopening and refreshing its Root grant.
An upgrade approval grants no new Auth authority. Existing approvals and
revocations keep their original code and controller bindings.

Host requires completed grant operations before admitting managed Root maintenance. A pending Root upgrade blocks a new grant. After maintenance completes, new approvals bind the verified successor module.

## Issuer endpoints

The same optional `auth` feature exposes passive Canic-owned transport contracts
and `mount_auth_issuer_endpoints!` for application handlers:

| Export | Caller contract | Behavior |
| --- | --- | --- |
| `canic_issue_portable_credential` | Independently authenticated account | Reserve one exact intent before entropy/signing |
| `canic_renew_portable_credential` | Browser authenticated against the original login | Preserve grants, login deadline and exact renewal sequence |
| `canic_reconcile_portable_credential` | Original account or browser signer role | Lookup only; return original completion or unresolved evidence |
| `canic_revoke_portable_login` | Browser authenticated against the original login | Revoke through Auth's retained binding, retaining original results/deadline |

All four are replicated updates. Initial requests cannot supply an account,
issuer key, policy or deadline. Renewal's account is a selector verified through
Auth's retained browser binding. Input frames are capped at 8 KiB; replies at
128 KiB, with separate allocation/node/depth bounds. Canonical claims and proof
bytes remain supplier-owned and are returned unchanged. The application supplies
async issue/renew handlers and synchronous reconciliation/logout handlers. Mounting
installs no engine, key, storage, enrollment or timer.

Exact retries recover the original issuance or renewal. A lost reply does not authorize signing again. The issuer rechecks permission after suspension. Rotation during an outstanding renewal can leave its original reservation unresolved. A previously completed issue remains available through its original lookup.

Issuer logout authenticates the browser against its original login. An exact retry returns the retained deadline. Revocation fences late completion for that login and leaves other devices independent. Receiver logout ends the session at that receiver. The [browser adapter](../../crates/canic/browser/README.md) retains each operation with its original signer for recovery.

The local-signing fixture exercises reply rollback within a callback. Paid threshold signing has a separate dispatch and recovery boundary. [Managed issuer contract](#managed-browser-issuer-contract-156)

## Installed profile/browser composition

Run the headless browser suite with a prepared simulator, npm inputs and an installed Chromium:

```sh
make qualification-setup auth-browser-prepare
CANIC_AUTH_BROWSER_EXECUTABLE=/absolute/path/to/chromium make auth-profile-test
```

Two private profile receivers share an issuer and have separate Root grants. The fixture uses public test keys. It exercises account isolation, scoped reads and writes, interrupted issuance and renewal, logout recovery, and replay after key replacement. A receiver that loses its checkpoint stays closed. After refreshing a revoked grant, it refuses the former session even when the browser still reports it as ready. The independently enrolled receiver continues serving its user.

The [browser qualification record](https://github.com/dragginzgame/canic/blob/650c89827f2026890bd45fee92a7acae8ac81849/docs/demos/auth.md#installed-profilebrowser-composition) describes the injected failures, fixture clock and observed writes.

## Internet Identity account handoff for Toko

Internet Identity (II) delegates a short-lived session key for the application's
origin. On an authenticated update the issuer sees the account principal as the
IC caller. That principal alone does not identify the provider: an unrelated
key can also make authenticated calls. Keep the II-delegated account signer
available for initial issuance and original issue lookup. Give Canic the
separate portable browser public key in the issue request. The issuer derives
the credential subject from the authenticated account and checks Toko's allowed
grants. Browser renewal uses the issuer's retained account/login binding.
[ICP sign-in guide](https://docs.internetcomputer.org/guides/authentication/internet-identity/)

### Where Toko verifies the provider

The Rust reference implementation is DFINITY's `identity-attributes`. Its
`sign_in_finish` reads the signer and bundle attached to the authenticated IC
message. It checks the signer against `trusted_attribute_signers`, verifies the
bundle, then calls the application's callback with `msg_caller()`. The local
deployment must set that signer to its installed II principal and set
`frontend_origins` to the exact Toko frontend origin. The verifier checks the
origin and age and consumes a backend-issued nonce. The request body supplies
none of these trust settings. [Verifier source](https://github.com/dfinity/identity-attributes/blob/24da86edfd05bee13874e3f5a5da92f5b7978ee2/rust/src/lib.rs)
and [bundle checks](https://github.com/dfinity/identity-attributes/blob/24da86edfd05bee13874e3f5a5da92f5b7978ee2/rust/src/internal/verify.rs).

Toko's local fleet installs a separate verifier. Its `on_verified` callback
records an expiring admission for the authenticated principal. Only the configured
issuer may query that admission. The issuer captures the ingress caller, asks the
verifier about that principal, checks the application's allowed grants, and checks
the deadline again after obtaining entropy. Its disposable signing key binds the
account to the distinct browser public key. Toko owns these admission decisions.

Toko owns the passkey, verifier and end-to-end signup rehearsal. Use its [local signup guide](https://github.com/dragginzgame/toko#try-local-signup) for the current commands.

### Opt-in receiver

Select `auth-enrollment` for each participating Wasm. It includes the `endpoints`
runtime for named application methods. Declare the shared fleet policy once. This
example uses a disposable issuer; bind the fixture's actual issuer before planning.

```toml
[apps.toko.fleets.local.receiver_policy]
root = "root"
types = ["user_hub", "user_shard"]
issuer = "rrkah-fqaaa-aaaaa-aaaaq-cai"
role = "user"
network_id = "1111111111111111111111111111111111111111111111111111111111111111"
audience_id = "2222222222222222222222222222222222222222222222222222222222222222"
[apps.toko.fleets.local.receiver_policy.limits]
default_session_secs = 60
max_session_secs = 1800
max_proof_ttl_ns = 60000000000
max_admitted_logins = 10_000
```

In this example, `toko` is the app selected by `--app toko`. The issuer and
receivers use the pair `(network_id, audience_id)` to identify the intended
audience of a credential. Choose the audience explicitly and keep it stable
when renaming the app or moving its directory. To keep credentials for staging
and production separate on the same Auth network, give them different audience IDs.

For existing configs, rename `application_id` to `audience_id` in both
`receiver_policy` and any explicit `auth` grants. Keep the same hex value to
preserve the credential audience. Canic passes the decoded 32 bytes to IC Auth
in its protocol field `application_id`.

`types` selects app canister types. The `role` field selects the credential
role they accept. Receivers inherit the IC Auth starting profile. Set
`limits.max_sessions` for physical sessions and `limits.max_admitted_logins`
for retained (issuer, account, device slot) rows. The supplier defaults are 100,000 sessions and 125,000 retained device slots. Session expiry and logout retain the device-generation fence until its protection deadline. Auth can then reclaim the slot. A full
login table refuses a new slot even when the receiver has spare session capacity.
One issuer with 10,000 accounts using one device slot each needs 10,000 rows.
Eight used slots per account would need 80,000. The installed test qualified
10,000 single-slot accounts with at most 32 active sessions. See the
[0.51 checkpoint measurement](https://github.com/dragginzgame/canic/blob/004623bd955a18d4bcb8ac2f79aa5a514162b12b/docs/qualification/history.md#ic-auth-051-stable-receivers--2026-11-26)
before choosing a larger limit.

Canic reopens the receiver with its saved install policy. Editing fleet TOML
changes future installs. IC Auth 0.53 supports raising selected capacity limits
when reopening a checkpoint, but Canic exposes no operation to resize an
installed receiver.

Use the lower-level handler mounts for custom subject admission.

Each receiver still needs an individual Root grant. Existing explicit declarations
work. A selected receiver's grant can omit `root`, `issuer`, `role`, `network_id` and
`audience_id`. Explicit values must agree with the policy. Each grant keeps
its own receiver identity, verification key, scopes, controller and time window.

Named Store-backed creations and shard-pool approvals bind the encoded receiver
policy and the original application arguments to the approved install. An
independent hub installer can obtain those bytes from
`FleetConfig::receiver_install_args` with the resolved Root principal. The
named-service issuer path reserves the issuer principal and resolves the Root before installing receivers. For an explicit issuer principal, `fleet plan` requires a resolved Root for receiver installation. Bootstrap infrastructure first and plan the named Store-backed children.

Put the callable mount under `src/endpoints/` and the lifecycle mount in
`src/lifecycle.rs`. The app supplies a storage-opening function. Fresh install passes
`Some(&Install)`; upgrade with empty arguments passes `None`. A failed reopen traps in that hook.

```rust
// src/endpoints/mod.rs
canic::mount_auth_session!(read = "read");

// src/lifecycle.rs
canic::mount_auth_lifecycle!(storage = open);
```

The bootstrap receives the approved install envelope on fresh installation. An app that needs only its
own bytes reads `input.application`. A hub can validate the app nonce
alongside the approved Root, issuer and audience before the mount initializes
the receiver. With a topology-enabled shard pool, decode the inner
`canic::topology::Install`, call `check_root(input.root)` and use its application
bytes as the nonce. Attach the parent using the existing bounded principal cell.
On upgrade the hook accepts empty arguments and reopens the app and Auth stores.

Legacy revision `377fbce` checked the observed browser against the actual IC
caller before applying local scope policy in
`crates/canic-auth/src/api/application_authorization`. The rewrite retains that
check at entry and on resumption. IC Auth owns the current session decision.

Scoped handlers take only their Wire arguments. The endpoint attribute supplies a
handler-local `auth` binding for the admitted browser, account and declared scope.
Queries and updates use the same synchronous admission check. Each invocation
owns its binding. Async handlers recheck it after an await and before the next
privileged effect. Provisioning checks it across placement, delivery and allocation lookup.

```rust
#[canic::query(scope = "read", contract = signup::GetMe)]
fn get_me() -> Option<MyProfile> {
    profiles::find(auth.issuer(), auth.subject())
}
```

A scoped query or update returning `Result<T, E>` can select a synchronous
`scope_guard` with signature `fn(&Authorization) -> Result<(), E>`. Canic
passes the handler’s admitted authorization to it before entering the body.
A missing session or scope still rejects the call. An application refusal
returns the guard’s error through the ordinary Wire response.

```rust
fn project_owner(auth: &canic::auth::session::Authorization) -> Result<(), ProjectError> {
    ops::require_project_owner(auth.subject()).map(|_| ())
}

#[canic::query(scope = "read", scope_guard = project_owner, reply_limits = PROJECT_CREATE)]
fn get_beneficiary(id: Ulid) -> Result<BeneficiaryView, ProjectError> {
    ops::beneficiary::get(id).map(Into::into)
}
```

The same guard can protect a `scope = "write"` update. A separate `guard = …`
still runs before decoding. After an await, explicitly recheck the session and
any application ownership that can change before issuing the next effect.

For Toko, change `get_my_route(session: SessionView)` to `get_my_route()`
and use `Identity::from_authenticated_subject(auth.issuer(), auth.subject())?`.
Change `register(session: SessionView, name: String)` to `register(name: String)`
and call `provisioning::place::<Users>(&auth, canic::shard_pool!("user_shard"), retained_shard)`. Account validation,
row updates and post-await application ownership checks still belong to Toko.
For other async workflows, pass the local binding by reference and call
`auth.reauthorize()?` before another privileged effect, mapping the refusal
into the application's error type.

An internal coordinator can obtain the same binding with the fallible
`canic::auth::session::authorize("write")`. It takes the browser principal
and time from the current IC execution and returns `SessionReadRefusal` on
denial. Keep the binding across calls and recheck before each protected effect.
For example, Toko's project coordinator can use:

```rust
let auth = canic::auth::session::authorize("write").map_err(|_| CreationError::Forbidden)?;
let owner = Identity::from_authenticated_subject(auth.issuer(), auth.subject())
    .map_err(|_| CreationError::Forbidden)?;
host.associate(user, project).await?;
auth.reauthorize().map_err(|_| CreationError::Forbidden)?;
key.mark_ready(project)?;
```

For native contract generation, link each inspected actor into the CI executable
(for example, `use toko_user_hub as _;`) and enable `canic/inspection` in that
executable. Serialize `canic::inspection::methods("toko_user_hub", &schemas)?`.
This replaces parsing Rust signatures and mount macro bodies. The map uses the
effective IC export name and includes the mode, Wire ID, request and reply.
Each direction carries its Rust root and the Wire registry’s reachable definitions.
JSON represents each 64-bit ID as a hexadecimal string. The normal Wasm build omits the collector.

Start with `canic::inspection::Schemas::default()`. For a Serde-only root,
register its exact type and checked layout, for example
`schemas.describe_as::<Option<ProjectFilter>, Option<ProjectFilterLayout>>()`.
Use a named Wire layout for recursive types and keep Toko’s application byte
fixtures to demonstrate that the projected layout matches its Serde codec.
An unavailable projection identifies the export and failing direction.

Existing clients still send unit for the read and a string
for registration. The portable session establishment and read replies still use
`SessionView`.

Controller refresh pulls the individual receiver's grant. The standard DB hub
and shard reopen both application data and the Auth checkpoint. The installed
User Directory qualification checks that private reads stay closed until fresh
enrollment and recover the original account's row after refresh.

## Refresh a receiver

Use an explicit Auth grant for an already bound receiver. For children created later under an approved branch, use [placement enrollment](#enroll-future-children-during-placement). Root records each verified child independently. If its first refresh fails, placement can return the installed child with enrollment pending. Private reads require a session admitted at that receiver.

| Receiver controller | Where the operator sends a signed refresh |
| --- | --- |
| Root | Call `refresh_auth_receiver` on Root with the registered receiver principal. Root calls `canic_refresh_auth` on the receiver. |
| Independent operator | Call `canic_refresh_auth` directly on the receiver using the unit request from `enrollment::encode_refresh_request()`. |

The receiver checks the caller and pulls its own snapshot from its configured Root. A transport timeout leaves the outcome unknown. An overlapping call cannot replace an active refresh. If Root goes offline, the last accepted snapshot remains usable only until its original freshness deadline. After revocation or expiry, a successful configuration call alone cannot authorize private reads.

Legacy revision `377fbce` checked fleet audience, role scopes and issuer deadlines in `crates/canic-core/src/domain/policy/pure/auth/root_provisioning/`. Canic additionally binds each snapshot to the actual receiver principal and refresh challenge.

## Run locally

With prepared PocketIC, run `make auth-test` for the installed Auth suite. To focus on a particular boundary:

```sh
bash scripts/dev/test-auth.sh auth_enrollment_tests
bash scripts/dev/test-auth.sh auth_issuer_tests
bash scripts/dev/test-auth.sh auth_logout_tests
```

The enrollment cases exercise concurrent refreshes, lost callbacks, Root outages and expiry. Issuer and logout cases check exact replay, signature counts, rotation during renewal and reply rollback. Browser qualification needs Chromium and runs separately. [Browser setup](#installed-profilebrowser-composition)

## Inputs and limits

Fresh stateful Auth installations use stable leases exclusively. Existing 0.50 owners require their original executables. A receiver upgrade seals the checkpoint and the next executable reopens it before an authenticated Root refresh.

Auth 0.56.0 uses a new portable-claims signing domain and rejects earlier claims and stable issuer and receiver checkpoints. Upgrade issuers and receivers together on fresh Auth state, enroll the receivers, and obtain new browser credentials.

Auth 0.57.0 names the audience field `application_id` in Rust and TypeScript. It preserves 0.56.0 signed claims and checkpoint layouts.

The product and qualification Cargo lockfiles record the selected registry engine and Wire contracts. Session
admission and read replies carry the verified optional `ext` field (up to
4096 bytes). In a scoped endpoint, `auth.user_id()` returns these verified bytes
as `Option<&[u8]>`. Pre-registration sessions may have no binding. Toko can
interpret the bytes as a ULID and still route by `auth.subject()`. The basic `auth` feature selects
only passive contracts; `auth-enrollment` selects `receiver-stable` and
`ed25519-verification`. Applications can mount credential issuance with `auth-issuer`. The qualification fixture also exercises local signing. The exact tested artifact is recorded in
[qualification history](https://github.com/dragginzgame/canic/blob/004623bd955a18d4bcb8ac2f79aa5a514162b12b/docs/qualification/history.md).

Application signing and the native test verifier use Platform’s `ed25519` capability as `ic-platform-crypto`. Enrollment and the qualification issuer both call `canic::entropy::fresh(300)`.
The helper uses Platform’s `raw_rand` codec with a six-byte request budget and
a 42-byte reply budget.
Application canisters can enable Canic's `raw-rand` feature and call
`canic::entropy::fresh(10).await` for 32 bytes with a ten-second bounded wait.
A failure returns to the caller after that attempt. The application owns ID
generation and rechecks authorization after the await. Enrollment separately
rechecks its challenge and deadline. [Canic #34](https://github.com/dragginzgame/canic/issues/34)

A controller-approved Root grant bounds each receiver’s admission. During managed Root maintenance, Host compares the retained enrollment commitment before and after installation. Coordinate refreshes and grant changes during that window. [Installed Auth qualification](../../qualification/README.md#root-managed-peer-installation-and-recovery)

## Stateful Auth storage

Auth is optional. A fleet selecting `receiver_policy` always gets a stable
receiver. A fresh installation uses the supplier selected in the workspace lockfile. Upgrades require a compatible checkpoint. Earlier fleets with unsupported layouts require their original executables.

The receiver seals the supplier checkpoint and its own configuration and
challenge sequence. Reopen requires the successor canister version, matching
configuration and a fresh authenticated Root pull. Refresh a hub through its
controller or a Root-controlled shard through `refresh_auth_receiver`.
Applications using `canic/auth-enrollment` mount
`mount_auth_lifecycle!(storage = open)`. Their bootstrap supplies
`session::stable::{ENGINE_KEY, HOST_KEY}` alongside application leases.
The `storage` macro argument is the bootstrap function. The installed qualification checks that changing the maximum login lifetime
in the successor executable causes reopen to fail.

Issuers select `canic/auth-issuer`, pass a dedicated lease to
`auth::issuer::StableIssuer`, and seal their signing policy with the engine.
Root retains its own grant and revocation obligations. The installed witness
uses local Ed25519 signing and checks unresolved operations across restart.

The installed Root upgrade witness exercises active and revoked receivers. Host compares the retained enrollment commitment across managed maintenance.

## Managed browser issuer contract (#156)

The local threshold Ed25519 witness uses Platform’s management adapter. The service retains
its key reference, public authority binding and issuer records. Initial setup
binds the public key to the service. Reopening requires the retained binding.
Each fresh issue or renewal uses the IC’s quoted Ed25519 fee. The issuer checks
the quote against the operator-approved per-signature cycle cap before dispatch
and attaches the quoted amount. Auth’s existing issuance limits bound admission.
A retained retry or reconciliation performs no paid signing call.
Rotation requires an explicit new authority and receiver refresh. The application
owns account verification and allowed grants, including when it also receives
credentials. An uncertain signature is lookup-only. A snapshot contains no
private signing seed.

Legacy Canic revision `377fbceb3994c9d1f3033979ef4e4ce9e6b85801`,
`crates/canic-auth/src/ops/issuer/issuance/tests/retry/mod.rs`, tested reuse
of an existing nonce and refusal after clock rollback, expiry or a key change.
Keep that retry boundary across asynchronous threshold signing. The ordinary browser fixture uses a local test key. The separate installed threshold
witness on PocketIC calls `schnorr_public_key` and `sign_with_schnorr`.
It issues and renews a browser credential, rotates to a new derivation path, and
requires Root’s explicit key replacement and a receiver refresh for admission.
After upgrade it checks the retained record, then requires a successful lookup
of the same IC public key before admitting new signing work. No mainnet fee
or mainnet service availability was measured.

Set `issuer = { service = "user_hub" }` in the fleet’s `receiver_policy` to use
the named permanent service. The service may also receive credentials. Root
reserves its principal before installing the first receiver. It takes an
available standby, or spends the service’s original creation budget once.
The fleet journal binds the returned principal into each selected install.
Resume the same approval after an interruption. An unresolved creation keeps
its slot occupied. Receiver grants and refresh remain separate operations.

### Mounting issuance on an application

Enable `canic/auth-issuer` on the application crate. Use the existing
`mount_auth_issuer_endpoints!` handlers. In the issue and renewal handlers call
`input.prepare` with the stable engine, captured caller, current authority and
application permission check. Return a retained result immediately. For a fresh
ticket obtain entropy and call `prepare_signature`, rechecking the account and
scopes against the retained intent. Sign the SHA-256 digest of the returned
claims and pass the response to `complete_ed25519`. An asynchronous signer
requires another application permission and deadline check on callback.
For threshold custody, persist `ThresholdKey` with the protected authority and
engine checkpoint. Derive the public key with `ThresholdKey::path(generation)`
under the service’s own principal. Check it with `ThresholdKey::verify`.
Platform Runtime’s `schnorr` feature exposes `schnorr::sign_ed25519`; supply its trusted
key name, path, the claims digest and the retained maximum fee. Its transport
issues one management call. An unknown result stays in the Auth journal.
The application supplies its current permission check to `complete_ed25519`
when the callback returns. Lookup calls `input.reconcile`. Logout calls `input.revoke`.

Use the application's existing storage bootstrap to allocate the issuer lease.
Create `StableIssuer` at install, seal it before upgrade and reopen it with the
same configuration and protected key binding afterward. The local
[issuer fixture](../../qualification/canic-auth-witness/src/issuer/mod.rs) and
[checkpoint hooks](../../qualification/canic-auth-witness/src/issuer/checkpoint.rs)
show these calls together. The application selects its signer. Mounting issuer
endpoints makes no threshold-signing call.

### Use an installed issuer during managed local startup

For a persistent local fleet, set `receiver_policy.issuer = { service = "hub" }`, configure `local_fixture.program`, and set `key = "installed_issuer"` on each pool that should trust the Hub. Keep the pool’s scopes and validity window in the declaration.

After verifying the installed services, `canic fleet start` calls the fixture with JSON on stdin. When `phase` is `prepare_pool_issuer`, use `issuer` (the verified Hub principal), initialize or reopen the Hub’s signing state, and print one JSON object with `issuer` and `key`. The key is the Hub’s 32-byte public verification key encoded as 64 lowercase hexadecimal digits. The fixture must return the same key on retry, including after a lost reply. The signing seed stays with the Hub.

Host calls this phase once per start for all opted-in pools. It checks the returned principal and records the public key in each pool’s placement review. The existing `initialize` phase receives the placement approvals afterward. A restart that observes a different key stops before applying placement. Restore the original signing state to resume under that approval.

### Enroll named services during local startup

For an installed service selected by `receiver_policy.types`, add an entry to the local fleet’s existing `auth` list. The receiver must be a direct application child of Root. Use the installed issuer fixture described above.

```toml
[[apps.toko.fleets.local.auth]]
receiver = "project_directory"
key = "installed_issuer"
scopes = ["read"]
not_before_ns = 1
expires_at_ns = 2000000000000000000
```

Choose a validity window that covers deployment. `canic fleet start` pins the installed receiver and the issuer from its install policy, grants the listed scopes through Root, then asks that receiver to refresh. Further starts reuse the retained results. Changed grant terms require fresh operator approval. Receiver lifecycle refresh after an upgrade remains the application's responsibility.
