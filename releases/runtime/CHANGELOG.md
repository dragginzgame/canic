# Canic runtime changelog

Root, the Canic runtime libraries, the retirement module and the examples have shared this release group since 0.289.0. [Earlier combined releases](../history.md)

## [0.304.4] - 2026-12-05

### 🎯 Qualification

- Verify both growth choices from a full Hub, empty-shard closure with Root offline, and recovery of pending profile writes on their original allocation. A refused upgrade preserves the populated 0.304.2 Hub image. [#228 — Hub-owned user-shard scaling limits](https://github.com/dragginzgame/canic/issues/228)

With the local simulator prepared, run the installed sharding scenarios.

```sh
bash scripts/dev/test-store.sh sharding
```

## [0.304.3] - 2026-12-05

- Fresh shared-shard pools keep their scaling limits on the Hub. They start with one shard allowed and 100 seats per shard. Existing pool state and the old config fields require a fresh-install cutover. On a running user-directory fleet, inspect the retained policy, then allow a second shard on demand.

```sh
canic fleet call --canister hub --identity operator observe-shard-pool shard
canic fleet call --canister hub --identity operator raise-shard-count shard 2
```

- Root now shares the same startup funding decision across admission, balance reservation and standby reuse. The existing 5% tolerance and lost-deposit recovery still apply.

### 📦 Dependencies

- Adopt IC Blob Storage and its Wire contract at 0.118.6 and IC DB at 0.53.6. Both workspaces resolve IC Storage 0.80.11.

### 🎯 Qualification

- Both workspaces select Toko Tooling 0.48.4. The peer recovery fixtures use IC Relay 0.2.9 to exercise lost acknowledgements and retry a pending delivery after upgrading both canisters.

## [0.304.2] - 2026-12-05

### ✨ Features

- Root honors a reviewed creation allocation for a permanent service. A reused standby keeps its principal. Root uses its existing deposit operation once when the standby's working balance is materially short. A pending transfer keeps its original exposure across restart. [Canic #226 — Evaluate funding named services at creation on managed local fleets](https://github.com/dragginzgame/canic/issues/226)

With the prepared simulator, exercise fresh allocation and standby recovery.

```sh
bash scripts/dev/test-publication.sh installed_pool_issuer
bash scripts/dev/test-store.sh dispatch
```

## [0.304.1] - 2026-12-04

- Carries the 0.304.0 runtime changes. Installed Blob recovery qualification now checks that expiry before start leaves the replacement module stopped, with its original install attempts and no uncertain-call failure. [#212 — Stop and start prechecks are recorded as uncertain](https://github.com/dragginzgame/canic/issues/212)

The 0.304.0 tag reached GitHub. Its combined publication gate stopped before registry upload.

## [0.304.0] - 2026-12-04

- A fresh Coordinator can retain the operator-approved role group and public key of an active subnet Root. Approval confirms the prepared key with that Root. Withdrawal keeps the revision and rejects delayed approvals. Destination Root controllers can grant a group access to selected receiver types. Role receivers can refresh from their installing Root and verify cross-Root deliveries locally for up to five minutes. [Canic #218 — Support receiver-bound role calls between enrolled subnet Roots](https://github.com/dragginzgame/canic/issues/218)

With the local simulator prepared, exercise replacement Root approval, key mismatch, withdrawal, and Ledger-to-Discovery lookup and delivery on two synthetic subnets.

```sh
bash scripts/dev/test-root.sh operator_bootstraps_independent_roots_on_selected_subnets
bash scripts/dev/test-publication.sh staged_deployment
```

- Root binds registry placement and lookup replies to the retained registry principal and request key. Clients return `AcquireError::InstanceMismatch` before caching a mismatched allocation. Upgrade Root and its callers together for these Wire contracts. On first use after upgrade, a registry rechecks each older cached binding against Root without spending cycles. [#219 — Bind instance placement replies to the request key](https://github.com/dragginzgame/canic/issues/219)

With the local simulator prepared, exercise reply loss, substitution and recovery:

```sh
bash scripts/dev/test-store.sh sharding
```

- Directory recipients retain fleet routing groups and select service hubs locally by HRW over subnet principals. A fresh Coordinator retains operator-approved routing generations. Pair this runtime with the 0.304.1 tools for fleet deployment and browser client generation. [Canic #223 — Ship and qualify HRW subnet routing for canisters and browser clients](https://github.com/dragginzgame/canic/issues/223)

In this workspace, run the deterministic selector test:

```sh
cargo test --locked -p canic --features endpoints topology::routing
```

- Application parents ask the installing Root for their direct child's balance before charging a funding grant. A refused balance check leaves its budget and payment sequence intact. A funding ledger created before the installer was recorded refuses new payments. [#213 — Verify child balances before funding](https://github.com/dragginzgame/canic/issues/213)
- Root preserves definite Store cache refusals and distinguishes a locally unsubmitted management request from a lost reply. A stop or start blocked before dispatch records the deadline or reserve outcome. [#210 — Recover unqueued upload and install](https://github.com/dragginzgame/canic/issues/210) [#211 — Preserve definite cache refusals](https://github.com/dragginzgame/canic/issues/211) [#212 — Classify stop and start prechecks](https://github.com/dragginzgame/canic/issues/212)
- A database-free named service can mount Auth and a retained service directory with its own stable keys and attachment function. The service mount omits shard routes and shard storage. [#216 — Mount topology and Auth on a named service](https://github.com/dragginzgame/canic/issues/216) [#217 — Declare receiver storage keys and attach hooks](https://github.com/dragginzgame/canic/issues/217)

With the qualification simulator prepared, exercise parent funding and the named service's install and upgrade:

```sh
bash scripts/dev/test-store.sh directory
bash scripts/dev/test-auth.sh named_service_reopens
```

## [0.303.0] - 2026-12-04

### ✨ Features

- Root reads the retained slot generation and creation journal through the same lookup for shard, registry, singleton and worker placement. Each pool still enforces its own caller and availability checks.
- Applications inspecting child funding endpoints can enable `canic-management-protocol/inspection` alongside their actor’s inspection feature. The grant, status, refusal and receipt types supply their own Wire layouts. [Canic #209 — Expose the child funding Wire layouts from their owning types](https://github.com/dragginzgame/canic/issues/209)

To check the five mounted funding contracts locally, run

```sh
cargo test --locked --manifest-path qualification/Cargo.toml -p canic-directory-witness --features funding,inspection --lib mounted_funding_contracts
```

### 📦 Dependencies

- Both workspaces select IC DB 0.53.0 and Wire 0.34.8. The locked runtime also uses Blob Storage 0.118.3, Storage 0.80.10, Platform 0.35.3, Timers 0.46.24, Jobs 0.40.4, Entropy 0.7.6, Logging 0.26.5 and Metrics 0.30.28. Peer recovery qualification uses Relay 0.2.7.

## [0.302.1] - 2026-12-03

### 🛠️ Operator tools

- Use the same ready-spare rule for allocation, refill, and reporting. The refill timer skips report-only retirement counts. [Canic #205 — Share standby availability and keep refill scheduling independent of report fields](https://github.com/dragginzgame/canic/issues/205)
- Reuse the receiver's retained pool membership when admitting a grant, pulling a snapshot, acknowledging enrollment, or archiving a retirement. [Canic #206 — Read pooled Auth membership once per receiver decision](https://github.com/dragginzgame/canic/issues/206)
- Use one retained upgrade order and artifact lookup for child custody evidence. [Canic #207 — Share indexed child custody reads across maintenance projections](https://github.com/dragginzgame/canic/issues/207)
- Share stop and start observations between ordinary and application-hook upgrades. [Canic #208 — Share child stop and start observation checks across upgrade modes](https://github.com/dragginzgame/canic/issues/208)

With a prepared local simulator, check spare reservations and refill, pooled receiver enrollment, and maintenance custody.

```sh
bash scripts/dev/test-store.sh miner
bash scripts/dev/test-store.sh user-directory
bash scripts/dev/test-store.sh root-maintenance
```

## [0.302.0] - 2026-12-03

### ✨ Features

Root includes active retirements in its public standby status reply. Use matching tools and runtime builds. To exercise retirement and return to standby with a prepared local simulator, run

```sh
bash scripts/dev/test-store.sh directory
```

### 🎯 Qualification

- Measured one, two and eight scoped endpoints against equivalent Platform entrypoints. Module and code-section sizes matched across all six comparisons. [#199 — Investigate per-method Wasm code generated by Canic endpoint macros](https://github.com/dragginzgame/canic/issues/199)
- Updated the locked IC DB adapter and qualification dependency to 0.52.7.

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
