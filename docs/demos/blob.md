# Embedded Blob composition

The optional `canic` feature `blob` mounts three endpoints around the real
`ic_blob_storage::local::persistence::Service`. The installed application witness
is [canic-asset-catalog](../../qualification/canic-asset-catalog/src/lib.rs), in Canic's
qualification workspace. It is a finite local catalog example, not a provider
client or a production deployment recipe.

With `canic/inspection` and `canic/blob` enabled, the supplier describes the request and reply schemas for all three mounted Blob endpoints. The default native schema registry can inspect them directly.

The published 0.118.2 Service accepts the application’s Storage 0.80 lease.
Use `canic::blob::open_service` on install and reopen to attach the
Canic metrics store and log sink. Custom lifecycle hooks call
`canic::lifecycle::initialize_diagnostics()` first.
Use fresh backing for Blob 0.118.0. Callback receipts and reference-app catalogs have new Postcard prefixes. Keep populated instances on their original artifacts. The historical 0.100.6 catalog retains its original executable. [Storage #8](https://github.com/dragginzgame/ic-storage/issues/8)

The [Asset Library walkthrough](../../apps/examples/asset-library/DESIGN.md) builds the same actor without the qualification fault endpoint and installs it for a two-user exercise.

## Ownership and use

| Owner | Responsibility |
| --- | --- |
| Blob | Grants, object/reference identity, accounting, durable record and exact maintenance-attempt admission |
| Canic | Optional endpoint composition, exact Host approvals and Root management-effect custody |
| Application | Two admitted users, catalog names, four lifetime catalog entries, publication and release decisions |
| Platform / Wire | Generic IC execution and entrypoints / bounded codecs |
| Storage | One application-owned bootstrap with granted catalog and `blob.control.v1` leases |

`canic::mount_blob_endpoints!` binds explicit local execute, inspect and management
handlers. It mounts no lifecycle, storage owner, timer or activation. Public
uploader/manager calls preserve the actual ingress principal. Catalog operations
check the real user's permission before calling the same local Service under the
application's actual installation principal. No self-canister calls or awaits
occur in these transactions. A controller or manager is not automatically a user.

Catalog names, identities and capacity are checked before Blob mutation. The
catalog stores the original authorization and its own publication decision; it
does not mirror Blob liveness, counters or admission. Supplier ordinary errors
leave state unchanged. A later catalog persistence-encoding or reply-encoding
failure traps so the IC rolls back both stores. The qualification build's
controller-only fault selector (enabled by `fault-injection`) exercises those failures; it is not in the product
adapter. This test application must not be mistaken for a production actor.

Fresh installation takes explicit users, manager and Blob limits, binding both
records to the actual canister. Upgrade uses a method-bound unit argument, opens
both existing stores, and refuses missing/corrupt/foreign records. It never falls
back to initialization. Pre-upgrade requires Blob drained; post-upgrade retains
that state. The replicated `canic_readiness` endpoint reports `Fenced` while drained.
Only the matching explicit Blob activation can reopen admission. Inspection and
cleanup remain available under ordinary permissions while drained.

## What the actor looks like

The actor is an ordinary Rust module. This is the composition portion of the
current [catalog actor](../../qualification/canic-asset-catalog/src/canister/mod.rs),
with imports, application handlers and lifecycle hooks omitted:

```rust
canic::mount_blob_endpoints! {
    execute = crate::canister::execute_blob,
    inspect = crate::canister::inspect_blob,
    management = crate::canister::inspect_management,
}

fn execute_blob(caller: Principal, command: Command, now: u64) -> Result<Outcome, BlobError> {
    STATE.with_borrow_mut(|state| {
        state
            .as_mut()
            .expect("catalog")
            .blob
            .execute(caller, command, now)
    })
}
```

The mount captures the real caller and time, admits and decodes the supplier
contract, calls this handler locally and encodes the reply in the same transaction.
The application's `State` owns the real Blob Service and catalog. Its explicit
Platform `init`, `pre_upgrade` and `post_upgrade` hooks create, drain-check and
reopen those owners; mounting does not run them.

Auth uses the same composition style through `canic::mount_auth_endpoints!` and
`canic::mount_auth_issuer_endpoints!`, each with its own typed handlers. Custom
application methods use Platform's `#[runtime::query(...)]` or
`#[runtime::update(...)]` with explicit guards and codecs. There is no universal
actor base class or generic `canic::mount!` API in the current rewrite. Root and
Store remain separate infrastructure canisters; an application chooses its helpers.

## Composing another durable module

The catalog's optional `profile` feature embeds the existing profile engine
alongside Blob. Both use one Storage runtime and one application lifecycle. Profile
contributes its two stable requests to the combined manifest; the application
explicitly grants its namespace. After bootstrap, the lifecycle selects creation
or strict reopening:

```rust
// Fresh installation, after the actor's combined Storage bootstrap:
let blob = Service::create(
    blob_memory,
    installation,
    Installation {
        application: installation,
        manager: input.manager,
        limits: input.limits,
    },
).expect("fresh Blob");
let profiles = canic_profile_worker::state::State::create(&runtime);
```

The separate upgrade branch strictly reopens both:

```rust
let blob = Service::open(blob_memory, installation)
    .expect("existing Blob; no initialization fallback");
assert!(blob.is_drained(), "reopen retains closed admission");
let profiles = canic_profile_worker::state::State::open(&runtime);
```

The [composition root](../../qualification/canic-asset-catalog/src/canister/state.rs)
opens catalog, Blob and profile state. Profile owns its existing record format,
owner rules and revisions; it no longer allocates a private backing runtime.
Its separate `storage::open` helper preserves the standalone demo's original
two allocations and 32-page ceiling. This composed application admits four
allocations under its own 64-page ceiling. No generic participant registry,
second allocator or lifecycle state machine was added.

Application profile calls check actual catalog-user membership and profile
ownership. The actor chooses to close those calls while Blob is drained; it reads
Blob's actual state rather than copying an admission flag. Both profiles reopen
on upgrade, but access remains closed until the matching explicit activation.
Changing the durable participant set requires an explicit migration: upgrading
between Blob-only and profile-composed artifacts is refused without changing state.
An installed corruption case damages each profile allocation separately, through
Storage's named leases. The candidate refuses reopening while preserving every
byte of the damaged backing and the intact Blob/catalog observations; readiness
stays closed. A healthy sibling component never authorizes replacing failed state.
The same catalog rollback checks also run with both profiles populated: failed
Blob/catalog authorization and release preserve the entire backing. Filling the
four lifetime catalog slots still permits profile updates and asset cleanup.
Malformed profile frames and stale revisions preserve all three owners. The
application admits only two profile users, so this witness does not exercise the
profile engine's separate 16-owner capacity limit or physical memory exhaustion.
For a stateful DB and Auth receiver, declare Blob in the role lifecycle mount
with `suppliers = crate::receiver::blob::GROUPS => crate::receiver::blob::attach,`.
The group pairs Blob’s published `STORAGE_AUTHORITY` and `STORAGE_KEY` with
the `blob.` prefix. The attachment receives the admitted role storage and
opens the service on that lease. Install input is present only for fresh
creation. Ordinary upgrades must keep the same set of keys.
See the [installed receiver example](../../qualification/canic-schema-role/src/receiver.rs).

After `make canic`, build the optional composition without deploying it:

```sh
canic artifact build --manifest qualification/Cargo.toml --package canic-asset-catalog --features profile --output target/blob/composed.wasm
canic artifact inspect target/blob/composed.wasm
```

With simulator preparation complete, run its installed boundary checks using
`bash scripts/dev/test-blob.sh blob_profile_tests`.

## Run locally

Prerequisites: Rust 1.100.0 with the Wasm target, `make canic`, the prepared ICP
signer and simulator
assets from `make qualification-setup`. Nothing opens a desktop window.

```sh
canic artifact build --manifest qualification/Cargo.toml --package canic-asset-catalog --output target/blob-catalog.wasm
canic artifact inspect target/blob-catalog.wasm
make blob-test
```

`make blob-test` builds Blob-only and optional profile-composed executables through
Canic's existing artifact builder and runs the installed tests with synthetic cycles. `make blob-clippy` and `make blob-doc` check the adapter and its caller.

Canic mounts the typed Update, Query and Management contracts from `ic-blob-storage-wire`. The supplier owns the directional budgets and endpoint schemas. Blob Storage owns the Postcard persistence format. The predecessor tests check that a refused upgrade preserves the previous stable bytes and references. The input recorder reads locked Cargo metadata and records the selected supplier and consumer hashes for each run.

The [original Blob measurements](https://github.com/dragginzgame/canic/blob/650c89827f2026890bd45fee92a7acae8ac81849/docs/demos/blob.md#original-local-qualification-evidence--2026-11-15) identify the historical supplier inputs and results.

## Fleet provisioning and maintenance

The additional installed witness uses the real CLI, signer, separate Store and
Root. `fleet plan --install-args FILE` admits at most 4096 exact application bytes
with a published release. Apply never rereads that file. The creation plan, Store
pin, Root lease and actual management call bind the same bytes. The catalog's
initialization explicitly names Root as manager; its real installation principal
owns both stores. Arguments are not inferred from controller or parent roles.

For an upgrade, the app supplies its method-bound upgrade frame and the operator
selects `--upgrade-attempt N`. Every production Root supports this operation.

```sh
canic fleet plan --canister catalog --root-module ROOT_HASH --release PUBLICATION \
  --target CANISTER --previous-module OLD_HASH --install-args catalog-upgrade.bin \
  --upgrade-attempt 1 --identity canic-mainnet
canic fleet apply OPERATION --identity canic-mainnet
canic fleet status OPERATION
```

These commands require an existing configured Root/Store fleet, an app-defined
candidate Wasm and completed publication. They do not fund or deploy this fixture
automatically. The qualification-only Root also enables `fault-injection`; never
select that feature for a live deployment.

Root retains the original supplier attempt and request commitments in the existing
artifact lease, alongside its creation/upgrade journal. It observes closed admission,
stops the child, upgrades with exact bytes, verifies code/version, starts and inspects
the reopened service. Root finishes that exact attempt under the original upgrade approval. Unknown outcomes retain issued exposure;
reconciliation observes without resubmitting those effects. The witness loses each
drain/stop/upgrade/start/activation callback, reopens Root and resumes with new CLI
processes. Both users, shared references and a pending declaration survive. Changed
authority/arguments, malformed frames and stale activation refuse. Existing local
transaction rollback cases remain separate.

The predecessor test requires Storage 0.80 to refuse the populated 0.100.6 directory and preserve its bytes and maintenance admission. See its [binary provenance](../../qualification/canic-qualification/fixtures/README.md).
The named CLI journey retains its existing one-successor bound; repeated Root
admission is separately exercised for stale-attempt refusal. Whole-fleet configured
arguments and Host-driven Root/Store preservation of these records remain
unqualified and refuse rather than truncate custody. CUA5 records reuse the original
checked lease; older executables must refuse them. No supplier changes were needed.

Blob remains experimental: finite 64-record supplier history, four lifetime
catalog entries and declared-byte accounting. Releases do not free historical
slots or establish provider settlement. There are no Caffeine calls, certificates,
provider proofs, compaction, snapshot recovery or completed provider-journey claim.
The [supplier input policy](../../AGENTS.md#supplier-composition-boundaries) requires
the pinned immutable supplier input and requalification when it changes.

### Managed upgrade hooks

For a role with upgrade hooks, Root calls `canic_prepare_upgrade` while the old
module is running and `canic_finish_upgrade` after verifying and starting the
approved module. The child owns its maintenance state. A pending drain keeps
the child running. Observation of an issued attempt must have no side effects.
The Blob adapter supplies both handlers and binds closed-state evidence to the
installation, manager, configuration and supplier attempt. IC pre-upgrade and
post-upgrade entrypoints continue to own local lifecycle work.

The role opts in by mounting both update endpoints in its Wasm. Host examines
the same bytes it hashes for the plan, rejects a partial pair, and includes the
policy in the creation approval. Root retains that choice even when install
arguments are empty. For a role without hooks, installation arguments do not
imply upgrade arguments. For a hooked role, supply the exact next attempt with
`--upgrade-attempt`; omit `--install-args` when the successor accepts an empty
payload. An observed pending drain is polled once per second until the approval
expires. An uncertain dispatch requires reconciliation of the original attempt.

A role with its own maintenance rules can mount the pair directly.

```rust
canic::mount_upgrade_hooks!(prepare = prepare, finish = finish);
```

Both synchronous handlers receive `canic::lifecycle::upgrade::Request` and
return `Option<Progress>`. A genuinely fresh child starts active at attempt zero.
On prepare, fence new work and retain the next attempt. Return `Pending` until
outstanding work settles, then `Prepared` with the evidence needed to reopen.
An `Observe` request reads the retained state without advancing it. Preserve
the fence, attempt and evidence across the IC upgrade. In the finish handler,
compare the supplied attempt and evidence before making writes available in the
same message. Return `None` on a stale attempt or changed evidence. Exact retries
report the retained outcome. The Blob mount already supplies both handlers.
