# Deployment simplification measurements, 2026-12-05

The comparison uses the Canic working tree at `660b80e` immediately before and after the six refactors. Both builds include the dependency and tooling changes already present in that tree and use its locked inputs.

## Host performance

The fixture is an installed local fleet after adding a permanent child and upgrading its Store. Its copied journal contains seven operations, including an approved named upgrade. Both debug CLIs replayed that upgrade and returned identical approval JSON. Each ran twice to warm up, then twelve times on the same machine and journal, alternating which binary ran first in each pair. The file counts come from separate successful replays under Linux `strace`.

| Named upgrade replay | Before | After | Change |
| --- | ---: | ---: | ---: |
| Median CLI wall time | 469.2 ms | 462.5 ms | −1.4% |
| Complete journal directory enumerations | 4 | 3 | −1 |
| Successful opens of retained plan.json files | 46 | 40 | −6 |
| Successful opens of retained module.wasm files | 34 | 32 | −2 |

The removed enumeration was inside the locked admission step. The CLI still reads the information needed to resolve the selected child and publication. Timing samples overlapped. The file counts establish the reduction in work more clearly than the small timing difference. The benchmark covers local Host replay only. Canister instruction counts, network latency and fleet throughput were unmeasured.

## Production Root Wasm

Both artifacts were built with `canic artifact build --package canic-root --output PATH --json`. Gzip uses level 9 and a zero timestamp. Sizes are bytes.

| Measurement | Before | After | Change |
| --- | ---: | ---: | ---: |
| Complete Root Wasm | 2,199,664 | 2,199,685 | +21 |
| Wasm code section payload | 2,049,545 | 2,049,566 | +21 |
| Complete Wasm after gzip | 613,591 | 613,815 | +224 |

## Code changes

Counts compare the files against their captured working-tree contents. They count physical lines, including documentation comments and blank lines. Release notes and this report are outside the counts.

| Area | Files | Added | Removed | Net |
| --- | ---: | ---: | ---: | ---: |
| Production Rust | 13 | 309 | 212 | +97 |
| Rust tests | 2 | 31 | 0 | +31 |
| Qualification shell scripts | 7 | 18 | 38 | −20 |

- Fleet configuration checks the app-defined parent, type and permanent-service status in one place for install inputs, startup allocations and fixture-issued Auth. Each setting retains its own constraints.
- Named upgrade admission reads individual journal headers once under the lock and passes them into fleet custody validation. Request artifacts still require verification before retention.
- Host selects the next placement action for startup, guided deployment and status, and checks bootstrap completion after waiting. Interactive approval stays in the CLI.
- Each signed child method now selects its method name, Wire ID and request encoder together. Creation and upgrades share the observation method.
- Root uses the same funding rule during admission, reservation accounting and standby dispatch. The existing 5% tolerance applies to an observed standby shortfall. An uncertain deposit retains its original exposure.
- Eighteen qualification build sites now supply their Wasm destination to the builder. They retain their JSON records and skip the separate path extraction and copy.

Production Rust grew primarily in the explicit placement actions and per-payload request encoders. The reductions are in duplicated decisions, filesystem reads and shell steps.

## Verification

The affected CLI, Host and management package tests passed, including the new configuration cases. The management library also passed its tests with Root’s Auth and role-issuer features. Installed PocketIC cases covered named upgrade replay through four successive upgrades of an added child, managed startup with a fixture-issued key, standby reuse and a lost deposit reply. Focused Clippy, Rustdoc, ShellCheck, formatting and the tooling snapshot checks passed. The full release gate was outside this run.

## Second batch — Host and CLI

This comparison starts immediately after the first six refactors. It uses the same locked dependencies, seven-operation synthetic journal, warmups and alternating twelve-run timing method described above.

| Measurement | Before | After |
| --- | ---: | ---: |
| Median named upgrade replay | 462.4 ms | 458.8 ms |
| Successful plan.json opens / complete journal scans | 40 / 3 | 40 / 3 |
| Production Root Wasm | 2,199,685 bytes | 2,199,685 bytes |

The replay returned identical approval JSON. The 0.8% median difference falls within the observed timing variation. Both Root Wasm files compared byte-for-byte equal. Across 12 production Rust files, the changes removed 249 physical lines and added 161, a net reduction of 88. The service-binding regression gained 10 lines.

1. Signed child admission and reconciliation replies share one method-aware decoder with the management protocol’s reply budget.
2. Creation and upgrade replay share the decision to decode custody or reconciliation evidence. Each operation still checks its own status progression.
3. Named services and DB receivers share operator binding. Routing and funding remain independent. A plain service with neither role keeps its original application payload, while a DB receiver still receives its required install envelope.
4. Fleet installation planning looks up each child’s roles once and constructs the optional Coordinator approval alongside the artifact bytes it approves.
5. Auth and artifact plans share retained-plan review output. JSON uses the retained plan directly and text uses the journal status.
6. Artifact listings, placements and subnet comparisons share text/JSON selection and partial-result handling. Each command still determines whether its own results are complete.

The CLI produced byte-identical text, detailed text and JSON artifact listings from the fixture. A damaged copy of the journal produced identical partial output and failure exit status in both builds. The affected Host and CLI suites, the focused service-binding assertions, Clippy, Rustdoc, formatting and tooling checks passed.

Installed PocketIC qualification also passed for interrupted role-service pin delivery and four successive upgrades of an added permanent child, including replay after a lost reply.

## Third batch — artifact reads and fleet topology

The starting CLI includes the infrastructure-first build summary. The comparison uses the same locked dependencies and the same alternating debug-CLI timing method as the second batch, with two warmups and twelve measured invocations per binary.

| Median local wall time | Before | After |
| --- | ---: | ---: |
| Replay the retained named upgrade | 472.09 ms | 460.45 ms |
| Inspect the production Root Wasm | 8.22 ms | 7.28 ms |
| Show a 32-subnet fleet as a table | 15.69 ms | 12.90 ms |
| Show the same fleet as JSON | 15.68 ms | 13.28 ms |

The coordinated fleet fixture has one home instance and 31 project instances. Both binaries produced identical stdout and exit status on each measured command. These timings describe local Host work on this fixture. Root Wasm compared byte-for-byte equal at 2,199,685 bytes. Across nine production Rust files, this batch added 163 physical lines and removed 129, a net increase of 34.

1. Wasm inspection, build reporting and retained payload verification reuse the SHA-256 digest computed while reading the file. Wasm header checks, size limits and exact approval comparisons still run.
2. App builds index declared child names by parent once. The user-directory example produced the same four ordered build records, including Wasm hashes and client paths, after omitting elapsed time.
3. Subnet projection copies the services and instance policy it selects. It carries the shared fleet settings explicitly and avoids cloning sibling subnet declarations.
4. An explicit subnet goes directly to the existing installation and journal checks. An omitted subnet still requires unambiguous selection.
5. Fleet listings read the managed local state once and use that observation to select the running network. Both CLIs returned identical JSON in all six lifecycle states. A syscall trace of a running synthetic fleet showed two opens of owner.lock before and one after.
6. Fleet show builds only the requested output. Text skips JSON construction, and JSON skips human-readable routing descriptions and tables.

The affected Host and CLI suites, Clippy, Rustdoc, formatting and the tooling snapshot checks passed.

Installed PocketIC qualification passed for bootstrap, publication, explicit named subnet deployment and placement replay on a two-subnet fleet.

## Fourth batch of six

The baseline is the working tree immediately before this batch. The comparison uses the same Cargo workspace, lockfiles and four-canister user-directory app on both sides.

| Measurement | Before | After |
| --- | ---: | ---: |
| Cargo workspace layout queries per app build | 4 | 1 |
| Cargo package identity queries per app build | 4 | 4 |
| Production Root Wasm, bytes | 2,199,685 | 2,199,685 |
| Production Root Wasm, gzip bytes | 613,815 | 613,815 |

1. App builds share the layout for each selected canonical Cargo workspace. A second fixture with recipes in both the product and qualification workspaces issued one layout query for each workspace.
2. Publication admission and expected-manifest comparison share the full Wasm digest. The expected release still includes the length and every ordered chunk hash. A regression changes only a chunk hash and verifies rejection before journal creation.
3. App and fleet listings build rows for the selected output format. Eight comparisons across the counter and user-directory configurations produced byte-identical table and JSON output.
4. Both configuration loaders bind local state and validate through the same function after selecting their declarations.
5. Named and whole-fleet planning construct the suggested apply command in one place.
6. Apply and reconcile share CLI outcome formatting. Each still calls its own Host operation.

All four build records matched after omitting elapsed time, including canister order, artifact identities and client paths. Root Wasm matched byte for byte. Across seven production Rust files this batch added 140 physical lines and removed 91 (net +49). One regression test grew by four lines. The reduction is in repeated work and duplicated decisions.

Median warm-cache wall time for the four-canister build went from 1.918 s to 1.759 s across seven measured pairs, alternating run order after one warm-up pair. The installed simulator qualification was running concurrently, so the timing describes this local run.

Host and CLI tests, Clippy, Rustdoc, formatting and tooling snapshot checks passed. Installed PocketIC qualification passed for bootstrap followed by publication and placement application.
