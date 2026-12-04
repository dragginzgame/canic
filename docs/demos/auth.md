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

The witness uses the real `MemoryIssuer` with two login slots, four operations,
16 KiB retained result reservations, a 300-second login, 60-second proof window,
30-second completion window and 60-second result retention after the later
proof/completion deadline. Its application account differs from its installer.
It rechecks permission after real IC entropy; local test-key signing and result
publication share the callback transaction. Reply failure traps that transaction
and retains the earlier reservation as unresolved. Exact duplicate delivery and
reconciliation never start another signing attempt. Explicit supplier pruning
closes old epochs instead of making consumed request identities reusable.
An installed test rotates the fixture's signing key and authority generation
while a browser renewal awaits entropy. The callback and a duplicate renewal
are refused. Lookup of the renewal stays unresolved, while lookup of the
completed issue returns the original credential and deadline. A fresh device
login verifies under the replacement key. Rotation is an installation-owned
fixture control using public test seeds.

Run the selected installed cases with:

```sh
bash scripts/dev/test-auth.sh auth_issuer_tests
```

These tests independently verify signatures and count committed local signing
results. One credential is admitted through the real Root-enrolled receiver.
This is a local test-key witness, not a production key service or the complete
profile/browser journey. There is no external signer effect in this slice, and
no claim of external signing recovery or certified proof publication. A trapped
local signature is rolled back with its result and cannot escape the callback.

`MemoryIssuer::revoke_browser` verifies the captured browser against the original
account/login selectors and atomically revokes that login. Exact repeats return
the original deadline. Initial/renewal work completing later stays fenced; other
devices and retained completed results remain available. Missing or pruned records
refuse logout. The interruption fixture also refuses logout after an upgrade
that skips its issuer checkpoint. The installed `auth_logout_tests` cover these boundaries,
malformed input and post-mutation encoding failure rolling back revocation.
There is no Canic login index or reinterpretation of a browser as an account.
Receiver logout remains its separate, unchanged unit-input operation.

The [optional browser adapter](../../crates/canic/browser/README.md) now implements
Auth's issuer transport and adapts this login-specific logout to Auth cleanup.
It checks the original intent against the selected Ed25519 device's public key
before issuance, and derives the expected browser signer from that key.
It preserves original signer roles and clock conversion across lookup. Its generated codecs come
from the mounted Rust DTOs. The installed profile slice below advances
[Canic #11](https://github.com/dragginzgame/canic/issues/11).

## Installed profile/browser composition

The witness's optional `profile` feature reuses `canic-profile-worker::state`
without the worker's standalone entrypoints. There is one profile persistence
engine, with the same immutable owner/user binding, revision and capacity rules.
Auth supplies an authenticated subject under the receiver's one protected issuer
namespace. A browser is a transport identity; being an operator or controller
does not give access to a user's profile. The default profile worker remains
unchanged and does not acquire an Auth dependency.

Prepare the simulator/npm inputs, then select an already installed Chromium:

```sh
make qualification-setup auth-browser-prepare
CANIC_AUTH_BROWSER_EXECUTABLE=/absolute/path/to/chromium make auth-profile-test
```

This downloads no browser and runs headless, with no desktop windows. The browser
uses the real Platform SDK and Auth coordinator/journal against the simulator's
HTTP gateway with an explicit root key. The first profile canister issues credentials and also accepts them for its own
profile endpoints. A second profile canister accepts the same issuer. Each
receiver has an explicit Root grant. The single-Root test below exercises
the hub and shard topology separately. Qualification keys are public fixed seeds.

Eleven browser cases cover lost issuance, renewal and admission replies across renderer
reopening, independent device/user logins, profile isolation and immutable IDs,
reply-encoding failure rolling back actual profile writes, renewal and original
result lookup, logout/cleanup reopening, retained credential replay refusal,
wrong-scope admission with actual Unconfirmed cleanup, another renderer's logout
fencing a suspended SDK signer, and logout before an actual issuer result reaches
the coordinator. A blocked browser HTTP request preserves the cleanup attempt and
deadline across renderer loss; resumed cleanup confirms only authenticated replies.
An attempt timing out at the original cleanup deadline is explicitly resumed from
that same journal, never assigned a fresh deadline. The late issuer result cannot
restore readiness, and its unknown issuance remains visible even after confirmed
cleanup. Replacement uses a fresh key and journal; Auth refuses overwriting even
a finished journal. The old journal and revoked issuer login remain retained.
The fixture delays terminal key disposal until replacement admission, then checks
the exact old binding before deletion. Replayed old revocations leave the new
session and immutable profile owner intact; disposing an active login refuses
before invoking host custody. These are public fixed-seed custody hooks, not a
production wallet or key-deletion guarantee. The issuer fixture admits five retained
logins and three slots per account to include the revoked predecessor; revocation
does not reclaim its slot. The native harness independently observes six committed
signatures, five logins and exactly two successful profile writes.
The browser interruption fixture deliberately skips the Auth checkpoint on upgrade.
Both profiles reopen, but the receiver refuses the previously active login and
returns `Closed` on refresh.

The independent device requests only `read`: its authenticated profile read succeeds
while a write is refused without changing the stored profile. The final browser case
revokes one actual Root grant using a controller-signed HTTP call, then refreshes
that receiver through its existing direct enrollment pull. Cached browser readiness
cannot authorize reads or writes after that refresh. An exact configuration retry
cannot clear revocation, and the independently enrolled receiver remains usable.
Native observations require zero committed writes at the revoked receiver.
This checks authority at application execution; it does not claim that Root revocation
instantly invalidates a receiver's still-fresh earlier snapshot.

The local clock mapping subtracts one second from credential/session deadlines.
It is an explicit fixture assumption, not production cross-clock synchronization.
Auth's verification bucket starts empty; the harness allows twenty seconds of
simulated policy time before real-time browser progression. It does not bypass
budgets or extend accepted credentials/snapshots. Node output is bounded to 64 KiB
per stream and 90 seconds; the simulator has a separate 180-second lifetime.

This proves local composition, not a shipped Auth-enabled profile deployment.
The late-result case holds a real authenticated result after server completion;
it does not pause the issuer's remote entropy callback. Installed native tests
cover that callback fence and authority loss separately. Canic #11 now has installed
evidence for its selected Ed25519 browser flow. The Canic #9 prerequisite now has
an installed same-receiver supersession proof using Testkit 0.109.0's bounded
`advance_time`, supplied by [Tooling #11](https://github.com/dragginzgame/ic-tooling/issues/11).
The original production receipt window is unchanged. A stale active completion
cannot clear a newer pending refresh or overwrite its committed revoked snapshot;
both release orders preserve supplier metadata, deadlines and counters. Raw clock
changes and automatic progress remain forbidden while replies are held.
Production key custody,
certified issuer proofs remain unqualified. The stable Ed25519 path is described below.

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

### Installed Toko witness

From a prepared Toko checkout run `make test-ii-signup`. Its preparation and pinned
inputs are in `docs/development.md` under “Local Internet Identity signup”. The
verifier uses DFINITY's Git revision `24da86edfd05bee13874e3f5a5da92f5b7978ee2`.
The browser driver, verifier and test issuer are in `qualification/ii/browser.mjs`,
`qualification/toko-ii-verifier` and `qualification/toko-ii-test-issuer`.

The headless Chromium witness signs in to an installed II with a passkey, presents
the signed attributes, rejects a consumed nonce, and refuses credential issuance
to an unrelated self-authenticating key. The issuer binds the accepted account
to the browser key, and both hub and assigned shard enforce the resulting session.
The browser recovers an interrupted logout, then a fresh sign-in with a different
browser key returns to the same account, route and edited profile. The Canic
integration run also exercised a plain finish call from the unrelated key without
an II bundle. This covers the local handoff in [#21](https://github.com/dragginzgame/canic/issues/21).
It uses a disposable issuer and local root of trust.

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
whole-fleet bootstrap cannot yet bind an unresolved future Root into an app's
install envelope. Bootstrap infrastructure first for that arrangement.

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

## Toko signup and private shard reads

Toko's local signup witness uses the hub as its Auth receiver. A browser with
an expired hub session can renew at the installed issuer, look up that exact
renewal and present it to the hub. The hub recovers the original Toko user ID
and shard for the verified issuer and subject. A route identifies the destination;
the shard must make its own admission decision for any private read.

From the Toko checkout, with the documented Testkit server prepared:

```sh
make test-signup
```

### One Root for the hub and managed shards

Declare one `[[apps.toko.fleets.local.auth]]` table per **bound receiver slot**.
Each table contains all the grant fields listed above. Use the same `root` slot
and reviewed Root Wasm for both. For example, the hub table selects
`receiver = "user_hub"` and `receiver_controller = "operator"`. The shard
table selects its concrete slot, such as `receiver = "user_shard"`, and
`receiver_controller = "root"` (the default). Each shard instance needs its
own principal and approval. Declaring a component or allocating a placement key
does not enroll future instances. Existing single-table declarations still work.

With the local fleet bound, retain the two plans separately:

```sh
canic fleet auth plan --app toko --fleet local --receiver user_hub --controller "$OPERATOR"
canic fleet auth plan --app toko --fleet local --receiver user_shard --controller "$OPERATOR"
canic fleet apply "$HUB_PLAN" --app toko --fleet local --identity "$IDENTITY"
canic fleet apply "$SHARD_PLAN" --app toko --fleet local --identity "$IDENTITY"
```

To retire the shard, use its original configuration operation. Apply the returned
revocation plan and explicitly refresh the shard to observe the change:

```sh
canic fleet auth plan-revocation "$SHARD_PLAN" --app toko --fleet local
canic fleet apply "$SHARD_REVOCATION_PLAN" --app toko --fleet local --identity "$IDENTITY"
```

Mount `canic::mount_auth_refresh_endpoint!(crate::auth::pull_enrollment);` on
each receiver with `auth-enrollment` enabled. The async handler returns
`Result<(), enrollment::Error>` and uses the application's existing receiver
and its `begin → entropy → prepare → fetch → finish` sequence. The mount checks
the current IC caller against the canister's controllers before invoking the
handler. The installer has no residual refresh permission after control transfers.

| Update signed by the operator | Destination | Wire request |
| --- | --- | --- |
| `canic_refresh_auth` | Operator-controlled hub | `enrollment::REFRESH` with unit |
| `refresh_auth_receiver` | Shard's Root | `enrollment::TRIGGER_REFRESH` with the shard principal |

Both receivers mount `canic::mount_auth_refresh_endpoint!`. A direct caller sends
`enrollment::encode_refresh_request()?` to `enrollment::REFRESH_METHOD` and
decodes the returned bytes with `enrollment::decode_refresh_response`. A valid
request from an unrelated caller returns the typed `Error::Binding`. A malformed
frame traps during admission. The receiver contract uses the same method ID and
limits for either controller topology.

Root accepts the second update only from a controller and only for a registered
receiver. It sends a single cycle-free `canic_refresh_auth` update to that receiver.
The shard sees Root as its controller and calls back to its configured Root for
its own snapshot. The hub never has to proxy this call. Decode each result as
`Result<(), enrollment::Error>` with its response method ID. A transport
timeout leaves the refresh outcome unknown. Readiness and grant receipts do
not authorize automatic retries.

For example, a Rust operator client can encode the shard trigger using the
existing Wire codec. Submit these bytes in a signed update to Root:

```rust
use canic::auth::enrollment;
let bytes = ic_wire::encode(
    &shard_principal,
    ic_wire::Encoding::Frame {
        method: enrollment::TRIGGER_REFRESH,
        direction: ic_wire::Direction::Request,
    },
    enrollment::LIMITS,
)?;
```

The historical single-grant Root lacked this trigger. Use a fresh installation
for the current Auth contract. Root retains one stable record per receiver, including its grant, revision,
last request and reply, and terminal revocation. Root validates those records
on every reopen. A damaged record prevents reopening.

For a direct profile read, Toko's existing `user_shard::get_me` already looks
up the verified issuer and subject. Keep its input free of account selectors.
In the installed journey, check each boundary separately: a new shard starts
closed, an admitted user reads their own record on their assigned shard, the
other shard returns no record for that user, and an unenrolled caller cannot
read either. Exercise revocation both before and after the receiver refreshes;
the last accepted snapshot has a bounded freshness window. On upgrade, the
application reopens its database and the receiver reopens its own Auth checkpoint.
Serving sessions also requires an authenticated enrollment refresh.

Legacy review at `377fbceb3994c9d1f3033979ef4e4ce9e6b85801` covered
`crates/canic-core/src/domain/policy/pure/auth/root_provisioning/{mod.rs,tests/mod.rs}`
and its history at `e8605c44ffaf77ceb7ddaf85b374f42b7a48703d`. That policy
checked the protected fleet audience, allowed role scopes and issuer deadlines.
Those obligations still apply. The rewrite additionally binds each snapshot
to the actual receiver principal and an individual refresh challenge.

## Run locally

After `make canic` and `make qualification-setup`:

```sh
make auth-test
make auth-clippy auth-doc
```

For the installed enrollment concurrency and expiry cases alone:

```sh
bash scripts/dev/test-auth.sh auth_enrollment_tests
```

The concurrent case independently counts committed reservations, direct Root
dispatches and installed snapshots: an overlapping refresh cannot renew the
original deadline or create another call. The expiry case separates Root and
receiver onto two subnets so each real await can be interrupted. Expiry while
obtaining entropy leaves admission closed; expiry while fetching a snapshot
preserves the previous supplier metadata and application entry. Only a later
explicit refresh reserves a new window. These counters belong to the fixture,
not the production protocol. A Testkit 0.107.3 barrier now delays genuine Root
responses before publication for two independent receivers. Releasing the revoked
receiver first cannot install or replace the other's active grant, challenge or
deadline. The installer alone selects that qualification-only barrier; it supplies
no snapshot or authenticated marker. There are no simulated-time jumps while held.
A separate same-receiver case uses the bounded Testkit clock operation described
above and releases the expired continuation before or after the newer revoked
snapshot. This is controlled callback ordering, not arbitrary network scheduling.

The authority-loss case stops a still-active Root after a real
session is admitted. A transport rejection leaves
the previous snapshot and session deadlines intact. Failed refreshes retain their
original busy window; a later explicit retry cannot extend the old authority.
Queries admit the original session immediately before freshness expires and refuse
at and after that boundary. Root loss is not an instantaneous broadcast to
receivers: their already accepted authority remains bounded by its original lease.

The test builds through the same public artifact owner used by applications:

```sh
canic artifact build --manifest qualification/Cargo.toml --package canic-auth-witness --output target/auth/receiver.wasm
canic artifact build --package canic-root --output target/auth/root.wasm
canic artifact inspect target/auth/receiver.wasm
```

This uses PocketIC and synthetic cycles. It opens no browser and deploys nothing
to mainnet. The qualification-only canister is a separate application artifact,
not another shipped adapter package or default Canic dependency.

A Root that never issued a grant reopens its empty grant history after upgrade.
After a grant, the same receiver stays ineligible for recycling even after
revocation or upgrade. A managed Root upgrade compares the grant history before
and after installation. Schedule it while refreshes and grant changes are quiet.

## Inputs and limits

Fresh stateful Auth installations use stable leases exclusively. Existing 0.50 owners require their original executables. A receiver upgrade seals the checkpoint and the next executable reopens it before an authenticated Root refresh.

Auth 0.56.0 uses a new portable-claims signing domain and rejects earlier claims and stable issuer and receiver checkpoints. Upgrade issuers and receivers together on fresh Auth state, enroll the receivers, and obtain new browser credentials.

Auth 0.57.0 names the audience field `application_id` in Rust and TypeScript. It preserves 0.56.0 signed claims and checkpoint layouts.

Both lockfiles select registry engine `ic-auth` 0.57.0, `ic-auth-wire` 0.54.0 and
`ic-auth-protocol-types` 0.45.0. The private browser client is packed from the
independently qualified supplier revision `5c242bdda39e4b4a6acef560ab6b479ba7b615d2`. Session
admission and read replies carry the verified optional `ext` field (up to
4096 bytes). In a scoped endpoint, `auth.user_id()` returns these verified bytes
as `Option<&[u8]>`. Pre-registration sessions may have no binding. Toko can
interpret the bytes as a ULID and still route by `auth.subject()`. The basic `auth` feature selects
only passive contracts; `auth-enrollment` selects `receiver-stable` and
`ed25519-verification`. Only the qualification application's issuer additionally
selects `issuer-stable` and Platform's local signing API. No sibling edits, source copies or supplier publication
are required. The exact tested artifact is recorded in
[qualification history](https://github.com/dragginzgame/canic/blob/004623bd955a18d4bcb8ac2f79aa5a514162b12b/docs/qualification/history.md).

Application signing and the native test verifier now select registry Platform
0.35.1's `ed25519` capability as `ic-platform-crypto`. Enrollment and the qualification issuer both call `canic::entropy::fresh(300)`.
The helper uses Platform’s `raw_rand` codec with a six-byte request budget and
a 42-byte reply budget.
Application canisters can enable Canic's `raw-rand` feature and call
`canic::entropy::fresh(10).await` for 32 bytes with a ten-second bounded wait.
A failure returns to the caller after that attempt. The application owns ID
generation and rechecks authorization after the await. Enrollment separately
rechecks its challenge and deadline. [Canic #34](https://github.com/dragginzgame/canic/issues/34)

Product and qualification select Protocol 0.3.5 with Testkit 0.109.0.
The witness and its real Root use Runtime 0.23.17, and committed
Auth source uses the matching Types 0.21.2 boundary. Browser logout and transport
shipped in 0.219.0; [Canic #16](https://github.com/dragginzgame/canic/issues/16) and
[Canic #17](https://github.com/dragginzgame/canic/issues/17) are complete.
Production custody and the full application journey remain separate.

The witness has a controller-approved Root grant and a public test signer,
two session slots and bounded replay/verification state. It
proves caller mismatch and unauthorized configuration refusal, malformed frames,
ordinary cryptographic refusal charges, exact retries, current authority reads,
logout/replay, and actual reply-encoder failure rolling back Auth and application
state. It also covers a real enrollment callback trap, retained busy admission,
freshness-only refresh preserving the original session, in-flight revocation,
and a deliberately skipped checkpoint leaving the interruption witness closed. Native contract cases cover forged
bindings, stale/expired/conflicting replies and terminal revocation.

Canic's installed Ed25519 qualification covers the issuer lifecycle in
[#10](https://github.com/dragginzgame/canic/issues/10) and the profile browser
journey in [#11](https://github.com/dragginzgame/canic/issues/11). Two accounts
can recover independently after choosing the same issuance operation ID. The
receiver also returns the original receipt when a renderer loses the admission
reply and reopens its journal. See the [runnable qualification](../../qualification/README.md)
for enrollment, recovery, device replacement, logout and upgrade coverage.

Production key custody and certified proofs require separate qualification.

## Stateful Auth storage

Auth is optional. A fleet selecting `receiver_policy` always gets a stable
receiver. Remove the former `storage` field from the table. Install fresh
roles built for IC Auth 0.53. The installed upgrade tests cover receivers
created with this release. Keep earlier fleets on their original executables.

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
