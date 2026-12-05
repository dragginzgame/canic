# Provision an account on its assigned shard

The User Directory example has two durable owners. The hub retains the route for the authenticated `(issuer, subject)`. The shard retains the user row. Canic supplies placement and verifies the acknowledgement. The application defines the resource domain, ID, data, refusal type and schema. Enable the `provisioning` feature on the actors. [Runnable hub](../../apps/examples/user-directory/hub/src/lib.rs) · [Runnable shard](../../apps/examples/user-directory/shard/src/lib.rs)

## Public API

1. The hub calls `provisioning::place::<Users>(&auth, pool, retained_shard)`. A new account may request capacity. For a pending account, supply the original shard. Placement only looks up the retained route. A ready account can return locally under the required scope.
2. After the await, check whether another registration already inserted the reservation. Only the winner allocates a new ID. Persist the account, shard, ID and any initial application data together before calling the shard. Retries send that original binding and payload.
3. The shard authenticates its installed parent, checks `binding.check_target()`, and looks up the account. Insert on first use. A matching ID returns the original binding and preserves subsequent edits. A conflicting ID returns the application’s typed refusal.
4. `assignment.send(&request)` checks the destination and allocation before dispatch, reauthorizes after suspension and verifies the returned binding and current allocation. Before marking the hub row ready, reload it and call `receipt.require_same(&retained_binding)`. Commit without another await.

| Outcome | Hub action |
| --- | --- |
| `PlacementPending` or `PoolFull` | Report pending creation or exhaustion of the approved capacity. |
| `PlacementUnavailable` | Keep the pending reservation. The original target or allocation could not be verified. |
| `ProvisionPending` | The shard may have committed. Retry the original binding and payload. |
| `SendError::Refused(reason)` | Propagate the shard’s application refusal and keep the reservation pending. |
| Matching acknowledgement | Confirm the original row. A conflicting acknowledgement or lost write authority traps. |

## Compatibility and qualification

The current shard reply is `Result<Binding<Id>, Resource::Refusal>`. A hub expecting the older bare binding can lose the acknowledgement even if the shard committed. Coordinate both actors and their clients when changing this contract. Moving Root-owned claims to hub-local routing requires a fresh hub. The [historical Toko migration](https://github.com/dragginzgame/canic/blob/650c89827f2026890bd45fee92a7acae8ac81849/docs/demos/provisioning.md) records the application-specific payloads, error mapping and tested predecessor.

With prepared PocketIC, run the native routing checks and installed User Directory cases:

```sh
cargo test --locked -p canic --features provisioning sharding::
bash scripts/dev/test-store.sh user-directory
```

The installed cases exercise competing registrations, refusal from the assigned shard, lost acknowledgement, and logout during a pending call. An exact retry against a populated shard must preserve its stable bytes. [Qualification and expected outcomes](../../qualification/README.md#provision-an-account-on-its-assigned-shard)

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
`approve_child_creation` endpoint. By default, Root installs the ledger with
its project as its application parent. To install it as an Auth receiver,
include the ledger’s canister type in the fleet’s `receiver_policy.types`.
To authorize future ledgers to accept sessions, also approve a `pool_auth`
grant for the ledger component. The [installed singleton test](../../qualification/canic-qualification/tests/store_root_tests/db_role_tests_singleton.rs)
shows the receiver policy and grant together.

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
