# Migrating Toko signup to ordinary application rows

The current checkout names the provisioning identity `AuthSubject { issuer, subject }`.
Canic 0.244.0 and earlier expose it as `Account`. Updating the Rust type name
preserves the published provisioning frame. The current User Directory adapter derives its hub-local routing key from the resource domain, issuer and subject. A fresh hub is required when moving from Root-owned account claims. Toko’s existing direct hub routing API keeps its subject key.

## Durable hub routes in Canic 0.263.0

Toko’s user hub assigns a shard with `routes::assign_shard` before it calls
`provision_user`. To return a typed access refusal, append `Forbidden` to
`UserHubError` and review the changed Wire reply baseline. Keep existing variants
in order. In `apps/toko/user_hub/src/ops/mod.rs`, pass the check directly:

```rust
let placement = routes::assign_shard(USER_POOL, subject.into(), || auth.reauthorize())
    .await
    .map_err(|error| match error {
        routes::ReservationError::Authorization(_) => Error::Forbidden,
        routes::ReservationError::Placement(_) => Error::PlacementUnavailable,
    })?;
```

Continue matching the successful `Placement` as before, including pending, full
and growth refused. Only the assigned case can continue to shard provisioning.

Toko’s discovery hub uses an attested project caller. Its `DiscoveryHubError` is
a re-export of `DiscoveryShardError`, so append `Forbidden` to that shared enum
and review the affected Wire baselines. In `ops::assign_shard`, accept
`authorize: impl Fn() -> Result<(), DiscoveryHubError>` and return the inner error
from `ReservationError::Authorization(error)`. Map `ReservationError::Placement(_)`
to `DiscoveryHubError::Unavailable`. The endpoint can then use the same check
both during assignment and immediately before dispatch to the cache shard:

```rust
let reauthorize = || attestation.reauthorize().map_err(|_| DiscoveryHubError::Forbidden);
let shard = ops::assign_shard(wallet, &reauthorize).await?;
reauthorize()?;
```

The installed Canic witness covers revocation during growth and recovery of
the original allocation. In Toko’s installed `user_signup` and `discovery`
suites, check the public typed reply and verify the refused request leaves the
user profile or wallet association untouched.

## Coordinated hub and shard update (Canic #61)

In Toko’s `crates/toko/src/user/provisioning.rs`, add
`type Refusal = ProvisionRefusal;` to `Users: Resource`. Derive Serde
serialization and deserialization on Toko’s existing refusal enum. Include
Wire schema evidence when building endpoint inspection or browser codecs.
Keep the existing ULID, name validation, method name, limits and placement domain.

- In the [shard handler](provisioning/provision_user.rs),
  keep the parent guard, map a failed target check to `BindingConflict` and use
  `user::provision(&binding, &request.data)?`. Return `Ok(binding)` only on success.
- In the [hub handler](provisioning/register.rs),
  pass `SendError::Progress` to the existing progress handler. Map
  `SendError::Refused` into Toko’s existing `AccountError` before the ready transition.
  This preserves Toko’s public registration reply.

## Public API

All names below live in `canic::sharding::provisioning`. Enable the existing
`provisioning` feature on the actor graph. `Request`, `Binding`,
and `Progress` keep their data shapes. The provisioning reply changes as described below.

```rust
pub async fn place<'a, R: Resource>(
    auth: &'a Authorization,
    pool: &'a str,
    retained: Option<Principal>,
) -> Result<Assignment<'a, R>, Progress>;

impl<R: Resource> Assignment<'_, R> {
    pub fn shard(&self) -> Principal;
    pub async fn send(self, request: &Request<R::Id, R::Data>)
        -> Result<Binding<R::Id>, SendError<R::Refusal>>;
}

impl<I> Binding<I> {
    pub fn check_target(&self) -> Result<(), &'static str>;
}
impl<I: Eq> Binding<I> {
    pub fn require_same(&self, retained: &Self);
}
```

1. Validate the name synchronously, including on retries. An already-ready row
   can return locally under the endpoint's write scope. Pass `&auth` to
   `place`; it retains the scope declared on the endpoint. Supply the original shard for a pending row. That selects lookup
   only. On a miss, the hub reserves a route locally, requesting capacity from Root only when needed.
2. After placement, reuse the original row or reload the winner before inserting.
   Generate `Ulid::generate_prand()` only in the missing-row branch. The unique
   account lookup, insert and construction of the request execute without an
   await. Send the stored ID, shard and initial name, even when the retry has
   supplied a different name.
3. `send` verifies the account and destination, checks the hub's retained slot,
   generation and principal before dispatch and after the receipt, and rechecks
   the session after suspension. Its successful result has already matched the
   original request. Reload the local reservation, call `receipt.require_same`
   and update that row synchronously. Keep the interval between verification
   and the database write free of awaits.
4. At the shard, check `binding.check_target()` before touching the database.
   Validate the initial name even on replay. Match the immutable ID for the
   bound account. Insert only when the unique lookup misses. A matching retry
   acknowledges the original binding without replacing the current profile.

The user-directory example reads its unique issuer/subject indexes through IC DB’s generated keys. Its schema tests check that the largest route and user rows fit in 1 KiB. Applications own their row budgets and lookup policy. The placement
and transport APIs take no schema, database handle, callback or field names.

| Outcome | What the handler can establish |
| --- | --- |
| `PlacementPending` | Root reports an in-progress claim or busy creation. |
| `ProvisionPending` | A reservation exists and the shard call produced no usable acknowledgement. Retry its original binding and payload. |
| `SendError::Refused(reason)` | The shard returned the application refusal and the hub reverified the allocation. Propagate the reason and leave the reservation pending. |
| `PoolFull` | The approved pool's capacity is exhausted. |
| `PlacementUnavailable` | Root or the original target/allocation could not be verified. Preserve any pending reservation. |
| `Ready` | An existing ready row was read, or the matching reservation was confirmed. |

A conflicting decoded acknowledgement or lost write authority traps. The pending
reservation survives. Controller membership does not authorize signup.

## Compatibility and qualification

The shard reply changes from a bare binding to `Result<Binding<Id>, Resource::Refusal>`.
Rebuild both ends and regenerate clients or manifests that decode it. Quiesce
signups during the coordinated change. An undecodable mixed-version reply is
uncertain even if the shard committed. Requests, method names/IDs, budgets, placement key (domain plus length-prefixed issuer and
subject), HRW selector, install envelopes, fleet configuration, database leases,
schemas and stored row bytes are unchanged. Toko continues to use a native ULID
in its database and provisioning contract.

From Canic with a prepared local simulator:

```sh
cargo test --locked -p canic --features provisioning sharding::
bash scripts/dev/test-store.sh user-directory
bash scripts/dev/test-store.sh sharding
```

The installed User Directory test runs a real Root, hub and two managed shards.
It checks overlapping registrations, bounded capacity, independent Auth, a
stopped shard, retry while Root is stopped and replay with a pending hub and a populated
shard. The replay leaves the shard's stable memory byte-for-byte unchanged.
A conflicting row on the real shard returns the typed refusal through the hub and preserves both stores. A controlled responder at the disposable shard then returns a wrong ID and,
separately, the correct ID after logout. Neither response changes the pending
hub. The native IC DB test also reopens a populated record after editing its
name and checks a stale local confirmation against the winning reservation.

### Disposable Toko rehearsal

Before typed refusals, in a separate copy of Toko at `3ea25ea2d48d9c47356c99a8c585a7120e9506e3`, both role libraries
compiled natively and as IC Wasm. The installed `signup` and `user_shard`
cases passed on fresh installations and using these copied predecessor Wasms:

| Role | Original SHA-256 |
| --- | --- |
| Hub | `4cda0d86c2dac8399f209759c437c8b870a32c479b879942994150da384fe988` |
| Shard | `c9bf11a2f6168eee07881c004f0779b32c933e6520676593a4cd01b4fc8c464b` |

The rehearsal extended signup with the direct parent retry after rename
described below. The private profile still contained “Alice B” and the shard
stable bytes were identical. It used Toko's prepared Root, Store and fixture
issuer Wasms on PocketIC. Real Internet Identity login and production rollout
remain separate qualification paths.

### Run in Toko after migration

The typed reply is in the local Canic checkout. For a local trial, select a compatible workspace version in both manifests and add this override at the workspace roots (paths relative
to the manifest), then reconcile both lockfiles with Cargo and verify the
resolved `canic` source with `cargo tree -i canic` in each workspace.

```toml
# toko-new/Cargo.toml
[patch.crates-io]
canic = { path = "../canic/crates/canic" }

# toko-new/qualification/Cargo.toml (separate workspace)
[patch.crates-io]
canic = { path = "../../canic/crates/canic" }
```

From Toko's root with the prepared simulator, first copy the two original Wasms
to an external predecessor directory before rebuilding. Run with the new actors,
then repeat against the populated predecessor path.

```sh
export IC_TESTKIT_SERVER_DIRECTORY="$(cd ../canic && pwd)/target/qualification/server/prepared"
cargo test --locked -p user_hub -p user_shard
make test-signup test-user-shard
TOKO_PREDECESSOR_FLEET_DIR=/absolute/path/to/predecessor make test-signup test-user-shard
```

Keep the rename/replay regression in Toko's installed signup suite. After Alice
renames her profile, send the original `Provision<Users>` request from the hub
to her shard, assert the returned binding and compare both her current name and
the shard's stable bytes. A repeat call to a ready hub can return locally and
does not exercise this shard branch. Toko owns the final adoption run with its
selected lockfiles, actual predecessor Wasms and private account assertions.

### Project-funded singleton ledgers

Declare the ledger's application parent as `project`. Under the existing fleet
registry that allocates projects, select its singleton release and budget.

```toml
[apps.toko.fleets.local.registry.singleton]
component = "project_ledger"
release = { name = "project_ledger", version = "1" }
maximum = 2
creation_budget = 2000000000000
```

Host uses the registry's Store and deadline. Publish the ledger release first.
After capacity and registry approval, submit the planned per-parent request to Root’s
`approve_child_creation` endpoint. This path currently accepts a plain
topology install. Host refuses a selected Auth receiver policy for the ledger.

The project calls `canic::sharding::payment::acquire_placement` with the installed Root,
`Demand::Singleton("project_ledger".into())`, its maximum debit and zero cycles.
On a quote it calls again with the same maximum and the quoted sum of creation
fee and working cycles. Recover a pending or lost reply with the same request
and zero attachment. Root pins that claim to the calling project's original
allocation. The project must first have enough cycles to pay its quote.

Operating top-ups use a separate `top_up_children` entry for `project_ledger`.
Leave `project` out to give the registry no ongoing project funding edge.
Approve the finite payment rule against each installed project/ledger pair.
Both canisters must mount their funding endpoints.

## Changing a populated DB schema

For a fresh role that will migrate, declare the source and destination Storage keys at installation. The role owns the source and target schemas and the controller authorizes the transition. The installed example adds an index to a populated schema. It uses IC DB’s schema copy to freeze the source, advance bounded batches, resume by exact transition identity, validate and publish. The ordinary role then opens the destination under its new schema. The schema-copy example starts with both allocations present.

For a populated Project without a spare allocation, the approved migration executable may add one compiled-in DB target under the existing Project authority. Verify the complete predecessor roster before allocating. Keep topology, Auth, Blob and all application keys on their original allocations. Schema copying and publication retain their separate approvals. A later ordinary reopen must declare the complete successor roster.

In the migration build’s post-upgrade storage callback, replace the call to `role::open_child(None, ...)` with this one-time admission. Pass every application key from the installed Project, including picture and image keys and any keys enabled for that instance. Keep the original supplier groups, parent key and page budget. Canic contributes its existing Auth and topology keys.

```rust
let host = canic::role::admit_child_db_target(
    canic::storage::StorageGroup {
        authority: "project",
        prefix: "toko.project.",
        keys: &predecessor_keys,
    },
    blob_groups,
    "toko.project.parent.v1",
    None,
    "toko.project.indexed.v1",
);
```

The returned role storage exposes the new empty lease. Reattach the original participants using their reopen paths. The subsequent maintenance build uses ordinary `open_child` with both DB keys and can begin the separately authorized IC DB copy. If admission traps, the IC preserves the previous module and directory. After admission commits, use the complete successor roster for every upgrade, including a recovery build. Reapplying the one-time migration traps. The Project’s application schema and export-job replay are qualified downstream. [Toko Project migration](https://github.com/dragginzgame/toko-new/issues/52)

Run the installed example with `make db-test` after `make qualification-setup`.

In the installed DB transition witness, the controller upgrades into maintenance and advances the copy one row at a time. After interruption, reopen in resume mode with the same transition identity. Once validation finishes, explicitly publish and reopen with the successor schema. Publication retires the source allocation and makes the destination live. Both named keys stay in the role’s allocation roster. The witness retains the retired source. It checks the new score index after two reopens by looking up each original row and a missing score with a one-candidate query budget. [Installed transition](../../qualification/canic-db-witness/tests/transition/mod.rs)

### Selecting an application DB

Select `canic/stateful-role` for an Auth receiver with stable storage. A database-backed role additionally selects `canic/db-store` and declares its own `ic-db` dependency with the `logging` and `metrics` features. `canic::mount_db!(schema = Owner)` attaches that engine to Canic’s named leases and connects its diagnostics. Custom lifecycles that call IC DB directly use `canic::attach_db_diagnostics!()` on install and reopen. Use IC DB’s `get_unique` with the key generated for the application entity.

To expose operator inspection, designate one store and document its stable key.
Mount `canic::mount_db_inspection!(authorize = authorize, inspect = inspect)`.
The guard receives the caller before decoding. The handler returns the designated
store’s executable fingerprint and ordinary admission. For example, the DB witness
designates `app.db.v1`; the status returned by `canic db inspect` describes that
store even when `app.secondary.v1` has a different status. Declare application data
access separately with `#[canic::query]` and `#[canic::update]`.

### ID and cursor fields in DB endpoints

Use the entity’s declared primary key in your application DTO. For a ULID, expose a fixed `[u8; 16]` and convert with `Ulid::from_bytes` and `to_bytes`. An `Id<E>` exposes its declared key through `key()` and accepts it through `from_key`. Numeric keys keep their numeric representation.

Use `Option<canic::db::CursorBytes>` for a continuation. The transport bounds the bytes before the handler runs. Decode with the application’s `ic_db::QueryCursor::from_bytes(bytes.as_slice())` before resuming the query. IC DB checks that the decoded position belongs to the selected database and query. Return the next position with `canic::db::CursorBytes::new(cursor.to_bytes())`. The application owns the page contract and checks caller permissions on every request. [Installed catalog example](../../qualification/canic-schema-role/src/lib.rs)
