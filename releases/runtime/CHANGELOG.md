# Canic runtime changelog

Root, the Canic runtime libraries, Dormant and the examples have shared this release group since 0.289.0. [Earlier combined releases](../history.md)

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
