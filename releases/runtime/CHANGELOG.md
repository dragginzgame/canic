# Canic runtime changelog

Root, the Canic runtime libraries, the retirement module and the examples have shared this release group since 0.289.0. [Earlier combined releases](../history.md)

## [0.301.0] - 2026-12-03

Root enrolls future verified shards, registry instances and their singletons under an explicitly approved placement grant. The parent receives the installed principal immediately. Browser sign-in fetches the first snapshot and retries after an interrupted pull. With the local simulator prepared, exercise shard and repeated-parent enrollment.

```sh
bash scripts/dev/test-store.sh user-directory
bash scripts/dev/test-store.sh db-roles
```

The `canic-retired` package builds `retired.wasm`. Root controllers can list retiring canisters from the first recorded phase until they return to standby. Each row shows the current phase and proof deadline. Run these commands from a configured fleet with an updated Root and its controller PEM.

```sh
canic fleet retiring --identity /path/to/controller.pem
canic fleet retiring --identity /path/to/controller.pem --json
```

A previously enrolled receiver refreshes stale Root authority during browser sign-in while its grant is live. Sign-in can also retry a controller-started initial refresh once the original 30-second window expires. With the local simulator prepared, exercise idle sign-in, interrupted refresh, revocation and upgrade recovery.

```sh
bash scripts/dev/test-store.sh user-directory
```

Root can retain more than 32 Auth receivers. Existing grants, revocations and replay history reopen on upgrade. With the local simulator prepared, exercise 257 grants and a Root upgrade.

```sh
bash scripts/dev/test-auth.sh root_reopens_more_than_255_receivers_with_their_original_grants
```

A subnet Root can start with zero application services and an explicit child ceiling.
With PocketIC prepared, exercise installation, enrollment and upgrade on two subnets.

```sh
bash scripts/dev/test-root.sh operator_bootstraps_independent_roots_on_selected_subnets
```

## [0.300.0] - 2026-12-03

Both workspaces select IC DB 0.52.5.

Root retries a child creation the runtime could not queue under its original approval and deadline. An unqueued cycle deposit restores the previous charge and receipt. An unknown outcome keeps its original exposure.

DB browse accepts the displayed enum label and signed timestamp in a compound primary key. With the local simulator prepared, run the installed lookup and upgrade witness.

```sh
bash scripts/dev/test-store.sh db-roles
```

Root records a definitive standby creation rejection, returns its code on replay and releases the held subnet slot. Uncertain creation keeps its reservation. Endpoint mounts and Store callers share their frame handling.

From a configured fleet, inspect the standby rows using its Root controller PEM.

```sh
canic fleet standby-pool --identity /path/to/controller.pem
```

## [0.299.0] - 2026-12-03

The optional Blob mount selects Blob Storage and Blob Wire 0.118.2. Embedding projects can follow the supplier’s [Cashier inspection and funding procedure](https://github.com/dragginzgame/ic-blob-storage/blob/v0.118.2/docs/operations/storage-inspection.md).

Root admits new registry, shard, worker and per-parent singleton creation grants
up to 100T each. With the local simulator prepared, run the grant qualification.

```sh
bash scripts/dev/test-store.sh sharding
```

The optional `canic-coordinator` Wasm retains a controller's approval for a
subnet and its operator-installed Root. Exact retries return success after
upgrade. Conflicting reservations are refused. The operator calls `enroll_fleet_root` on Root to pin its Coordinator and
acknowledge the prepared subnet. That binding survives failure and upgrade.
Public subnet lookup then returns its principal.

From the Canic workspace, build the artifact locally:

```sh
canic artifact build --package canic-coordinator --output target/coordinator.wasm
```

## [0.298.3] - 2026-12-02

Root updates the active upgrade record in place during phase transitions. Directory delivery builds the routing tree once per revision during fanout and follows the parent chain for targeted delivery.

Both workspaces select IC DB and its schema macros at 0.52.3.

On an installed fleet, inspect Root's reports with the CLI.

```sh
canic fleet status
```

## [0.298.2] - 2026-12-02

Root’s managed upgrade hooks now use explicit prepare and finish operations with their existing Wire methods and journal positions.

Canic’s examples and qualification workspace use IC DB and its schema macros at 0.52.2.

With PocketIC prepared, exercise the DB roles and their generated Wire client locally.

```sh
bash scripts/dev/test-store.sh db-roles
```

## [0.298.1] - 2026-12-02

The installed shard verification regression exercises ledger proofs after upgrade. [Canic #177](https://github.com/dragginzgame/canic/issues/177)

Qualification builds the Relay counter against crates.io `ic-relay` 0.2.5, checks current placement exports, and uses Testkit for simulator setup. [Canic #178](https://github.com/dragginzgame/canic/issues/178), [Canic #180](https://github.com/dragginzgame/canic/issues/180), [Canic #182](https://github.com/dragginzgame/canic/issues/182)

The directory receiver and its host inspection test import one private query contract. [Canic #183](https://github.com/dragginzgame/canic/issues/183)

## [0.298.0] - 2026-12-02

A freshly enrolled managed shard retains its Root verification key across upgrades. A ready per-parent singleton can obtain a receiver-bound proof of its installed canister type.

With the simulator prepared, run the installed regression.

```sh
bash scripts/dev/test-store.sh db-roles
```

## [0.297.0] - 2026-12-02

### ➕ Added

Hubs can call `canic::sharding::routes::assign_shards(pool, &subjects, authorize)` with an application-bounded `List<Principal, N>`. Results preserve input order and duplicate wallets. On a pending or refused growth request, the result includes the reserved prefix and Root’s placement outcome. Retrying the original batch reuses committed assignments. The existing fleet grant controls growth. [Canic #176](https://github.com/dragginzgame/canic/issues/176)

Both workspaces select IC DB and its schema macros at 0.51.1.

From the Canic checkout, exercise overlapping batches, lost replies and retained occupancy:

```sh
cargo test --locked -p canic --features storage,sharding --lib sharding::routes
```

## [0.296.1] - 2026-12-02

### 🔧 Changed

Both workspaces require IC Wire 0.34.5 or a compatible patch. Wire now rejects a positional source mirror at compile time if its field order differs from the source's declared order. This check requires field-order metadata on the source type.

With the Wasm toolchain and Node.js installed, check the generated application clients. With PocketIC prepared, exercise the installed DB schema mount.

```sh
make check-wire-endpoints
bash scripts/dev/test-store.sh db-roles
```

## [0.296.0] - 2026-12-02

### 🔧 Changed

The optional DB adapter and qualification workspace use IC DB 0.51.0. Applications with stored Account or Subaccount fields need fresh stores or an application-owned data migration. Relay qualification uses the published 0.2.3 library and its matching counter fixture.

With PocketIC prepared, exercise the installed DB roles and the Relay counter upgrade.

```sh
bash scripts/dev/test-store.sh db-roles
bash scripts/dev/test-store.sh relay ../ic-relay
```

## [0.295.0] - 2026-12-02

### 🔧 Changed

Auth 0.57.0 and Auth Wire 0.54.0 expose the credential audience as `application_id`. Rebuild Rust and browser clients that use that field. The signed claims and checkpoint layout carry forward from 0.56.0. Blob Storage and Blob Wire now use 0.118.0. Use fresh Blob backing for the new callback receipt and reference-app catalog formats. Both workspaces select Toko Tooling 0.47.1.

With PocketIC and the browser dependencies prepared, exercise the mounted endpoints and generated browser client.

```sh
make auth-test auth-browser-test blob-test
```

Canic passes each endpoint’s declared request byte limit directly to IC Platform Runtime 0.23.31. Authorized oversized requests report their actual size and limit before Platform copies or decodes the input. Caller guards still run first. [IC Platform #48 — constant endpoint limits](https://github.com/dragginzgame/ic-platform/issues/48)

With PocketIC prepared, exercise the installed management endpoints.

```sh
make endpoint-test
```

Root exports two controller updates for enrollment and child funding. `change_auth_access` accepts `Grant`, `Replace` and `Revoke`. `change_child_funding` accepts `Configure` and `Stop` for Root-funded children. The five previous Root exports are retired. With a selected fleet, matching Root client and controller identity, pass a reviewed replacement as `{"Replace":{...}}` to rotate a grant. To close a funding grant, set `STOP_JSON` to `{"Stop":"<child-principal>"}` with the funded child’s principal.

```sh
canic fleet call --canister root --identity "$OPERATOR" change-auth-access "$REPLACE_JSON"
canic fleet call --canister root --identity "$OPERATOR" change-child-funding "$STOP_JSON"
```

### 🧪 Testing

Two compressed stable-memory images cover historical layout refusal. Removing four frozen Wasms saves 3.32 MiB. [Canic #168 — Trim frozen qualification Wasms](https://github.com/dragginzgame/canic/issues/168)

## [0.294.0] - 2026-12-01

### 🔧 Changed

Scoped queries and updates share one authorization function. Rebuilding the Toko Project draft with this change reduced its Wasm by 16.6 KiB. Applications keep their existing handler signatures and scope guards.

With the local simulator prepared, run the installed authorization tests.

```sh
make auth-test
```

Update endpoints now record instruction counts directly around the handler call. On the same Toko Project draft this saved another 9.6 KiB. With PocketIC prepared, check synchronous and asynchronous update measurements.

```sh
make metrics-test
```

Each annotated endpoint embeds one Wasm record for its name, mode, ownership, display types and directional limits. Matching request and reply limits occupy one budget in the record. Rebuild application Wasms and inspect them with the matching Canic tools.

### 🧪 Testing

Qualification uses the product IC DB engine for schema and allocation rollback tests. The retired IC DB 0.40.0 fixture and pin are removed.

## [0.293.1] - 2026-12-01

### ✨ Added

Applications can mount a guarded `canic_db_browse` query over their existing IC DB 0.50.3 session. The application chooses which stores, entities and fields may be read. [Canic #166 — read-only DB browsing](https://github.com/dragginzgame/canic/issues/166)

With the simulator prepared, exercise the signed client across an installed upgrade.

```sh
bash scripts/dev/test-store.sh db-roles
```

## [0.293.0] - 2026-12-01

### ⚠️ Breaking

Replaced `mount_db_endpoints!` with the opt-in `mount_db_inspection!` query. Applications own their typed reads, writes and guards. Clients can import `canic::db::inspection` with default features disabled. Multi-store applications document which store the query inspects. [Canic #161 — opt-in inspection](https://github.com/dragginzgame/canic/issues/161) · [Canic #162 — passive inspection types](https://github.com/dragginzgame/canic/issues/162) · [Canic #164 — designated store](https://github.com/dragginzgame/canic/issues/164)

Removed `canic::declare_account_row_lookup!`. Call IC DB’s `get_unique` with your entity’s generated issuer/subject key. The user-directory example defines these lookups next to its schema.

### 🔧 Changed

Compiled DB store attachment reports the stable key, create or reopen operation, and supplier failure when lifecycle admission traps. [Canic #163 — identify the failing store](https://github.com/dragginzgame/canic/issues/163)

Service reservation and standby refill now share the check that an issued inventory row still belongs to the original creation before recording its canister principal. [Canic #160 — Spare creation repeats the same canister](https://github.com/dragginzgame/canic/issues/160)

### 📦 Suppliers

DB-backed examples and qualification use IC DB and its schema macros at 0.50.2. Qualification keeps IC DB 0.40.0 for the predecessor upgrade test.

### ▶️ Try it

From the workspace root, run the example’s row-size test.

```sh
cargo test --locked -p example-user-directory-schema
```

## [0.292.1] - 2026-12-01

### 📦 Suppliers

Both workspaces use IC Wire 0.34.3. DB-backed examples and qualification use IC DB and schema macros 0.49.0. The predecessor build retains IC DB 0.40.0.

## [0.292.0] - 2026-11-30

Applications can mount a browser credential issuer backed by an IC threshold Ed25519 key. Root can reserve a named permanent issuer before installing its receivers. DB-backed examples use IC DB 0.47.0.

## [0.291.0] - 2026-11-30

### ⚠️ Breaking

Rust topology and inventory records expose `canister_type`. Directory lookup supports `by_type` and `unique_by_type`. Attested endpoint attributes select caller types with `canister_types`. Regenerate clients that inspect these records.

## [0.290.0] - 2026-11-30

### ⚠️ Breaking

Install a fresh Root. The placement storage format and standby refill approval have changed. Roots installed with the new format preserve adoption reservations across subsequent upgrades.

### ➕ Added

- A controller can adopt existing canisters with automatic refill disabled. Root retains the principal, former Root when supplied, minimum balance and two-hour quarantine cutoff for each reservation.
- Root reports the ready count publicly, including when no refill policy exists. Controllers can query individual inventory entries in pages of 32.

### 📦 Suppliers

DB-backed examples and qualification now use IC DB and its schema macros at 0.45.0. Generated schemas expose field declaration order and support opt-in auto-incrementing Nat32 and Nat64 primary keys. The upgrade refusal fixture retains its frozen 0.40.0 engine.

## [0.289.0] - 2026-11-30

### 📦 Suppliers

Both workspaces select IC DB 0.43.1 and IC Jobs 0.40.0. Relay qualification uses the 0.2.2 registry library and matching counter fixture. IC DB changed its stored format. To keep existing rows, export them with the previous executable and import them into a fresh store. Applications that persist Jobs checkpoints must migrate their saved records and retain the new eight-byte format identifier for restore.
