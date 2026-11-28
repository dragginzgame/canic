# Endpoint performance

The smaller Wire-based runtime leaves room for bounded diagnostics in every Canic actor. Each actor exposes `canic_metrics` and controller-only `canic_logs`. Supplier selection determines which additional readings are available.

Canic measures completed synchronous and asynchronous update handlers. Sampling starts after admission and decoding and ends when the handler returns, before reply encoding. A synchronous handler uses IC performance counter 0 for its message execution. An async handler uses counter 1 for its call context, including local callback execution across awaits. The IC attributes remote execution and other callers to their own contexts. The report measures instructions, while elapsed wait time and cycles have different units.

Each return, including a returned application error, contributes one sample. A trap before return produces no sample. If the final callback traps during reply encoding, its sample rolls back with that callback. Earlier messages in the call may already have committed. Queries remain unmeasured. [IC performance counters](https://docs.internetcomputer.org/references/ic-interface-spec/canister-interface/#performance-counter)

IC Metrics owns the summary arithmetic. Canic keys summaries by static exported
method names, so clients cannot allocate labels. Only executed handlers allocate
entries. Controller reads return up to sixteen names in lexical order with an
exclusive cursor. Separate pages observe the current incarnation independently.

Legacy Canic at `377fbce` used a static endpoint map in
`crates/canic-core/src/perf/mod.rs` and checked protected per-method instruction
counts in `qualification/canic-tests/tests/issuer_capacity`. This example keeps
those ownership boundaries and uses IC call contexts for async attribution. Root forwards reads
only for a ready ordinary child slot. It retains no second copy of the metrics.

A local PocketIC instruction-counter probe compared 100 calls to the same
one-add handler after its first recorded call. The plain loop used 4,129
instructions and the measured loop used 131,293, about 1,272 extra instructions
per sample. This measures the recorder around an already-known endpoint in
size-optimized Wasm. Ingress, Wire encoding and first-use allocation sit
outside that comparison.

## Sharing recordings across plugins

Endpoint instructions and timer events both use IC Metrics arithmetic. Canic
owns the per-method summaries. With its `metrics` feature, IC Timers 0.46.13
accepts an `Rc<MetricsStorage>`. Root and other packages call
`canic::lifecycle::initialize_timers()` to supply this handle from the
canister’s metrics store. Timer events update six wide
counters there, and Root reads their snapshot from that same handle. Repeated
reads preserve the counts. An absent source remains absent from the report.

For shared retention, distinguish a source, metric identity and unit, retain
overflow flags, and keep the counter and summary representations distinct.
IC Metrics 0.30.20 supplies `persistence::restore_counter` and
`persistence::restore_summary` for validating retained values. The historical
`ic-metrics-stable` one-map implementation is relevant prior art. A stable
adapter still needs an application-owned lease and an installed upgrade witness
under the current Storage contract.

The first integration registers timer counters and endpoint instruction
summaries as separate typed sources in Canic's per-canister heap store. The
composition root supplies the timer source to IC Timers at initialization.
One guarded `canic_metrics` query projects each selected source from the shared store.

A disposable installed witness using the published IC Timers 0.46.13 recorded two
endpoint calls and one completed timer callback in the same canister. Repeated
queries preserved both counts, the anonymous performance query was refused,
and an upgrade reset both sources. Durable retention remains a separate
increment and must qualify continuity across an installed upgrade.

The installed async qualification uses two canisters. It varies work before the call, on the callee and after the callback independently. Two overlapping calls return the number of active invocations seen at entry. The test compares their combined instruction samples with serial calls doing the same work. It also checks an immediate application error, a callback trap and the CLI codec for a report containing both synchronous and async updates. Run it with `make metrics-test` after `make qualification-setup`.
