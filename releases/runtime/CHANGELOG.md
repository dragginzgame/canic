# Canic runtime changelog

Root, the Canic runtime libraries, Dormant and the examples have shared this release group since 0.289.0. [Earlier combined releases](../history.md)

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
