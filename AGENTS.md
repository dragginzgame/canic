# Canic local instructions

This repository adopts the reviewed engineering baseline in
[TOKO-TOOLING.md](TOKO-TOOLING.md). Read it before changing this repo. Shared files
are managed by `.toko-tooling.snapshot`; update them through the authenticated
installer, never by editing installed bytes.

## Product and architecture

- Before starting any new subsystem or major mechanism, hold a grilling session
  with the maintainer. Challenge the user outcome, assumptions, legacy evidence,
  simpler alternatives, configuration versus runtime ownership, per-instance
  policy, authority, migration and failure recovery. Resolve scope and material
  design decisions together, then record the agreed outcome in the existing
  subsystem notes before implementation. Accepted roadmap scope alone does not
  replace this session. For example, introducing automatic replacement after an
  uncertain creation requires a session about who may authorize another debit.
  Fixing a status query to report an already-defined outcome is ordinary work
  within the accepted contract and can proceed directly.
- Derive Canic from user outcomes and platform constraints. Legacy Canic represents
  four years of engineering evidence, not mandatory feature parity. The current
  design is also revisable. Before substantive subsystem work, inspect the relevant
  `canic-legacy` implementation, regression tests and Git history read-only. Identify
  the failure it solved and changed assumptions; reuse sound solutions and applicable
  regressions. Record the revision, paths and decision in the existing subsystem
  notes. A note identifying the predecessor revision, relevant paths, failure
  and resulting design choice suffices for a follow-up on the same question.
  Revisit the evidence when the question, predecessor or assumptions change.
- Read the affected sections of the accepted
  [system design](docs/design/canic-system-design.md) before changing their contracts.
  Its [scope register](docs/design/canic-system-design.md#17-complete-capability-disposition-register)
  governs implementation admission. Current qualification scope belongs in
  [qualification/README.md](qualification/README.md); dated evidence belongs in
  [qualification history](docs/qualification/history.md). Neither release numbers
  nor renamed test packages establish milestone completion.
- Preserve App → Fleets → Canisters. App definitions own shared canister types, parent
  relationships and build inputs; fleets bind networks and deployed identities.
  Canister types and parentage grant no controller, application or spawn authority. Keep
  canister trees homogeneous: external operator/controller principals are separate
  metadata, never indented ancestors. Do not infer application parentage from IC
  controllers or routing links.
- Keep one canonical workflow per task. No aliases, convenience shortcuts, duplicate
  configuration mechanisms or generic workflow engines without a demonstrated need.
  Prefer extending existing owners over new packages or parallel paths.
- Write endpoints, schema mappings and helpers as ordinary Rust so native builds
  and VS Code see them. Keep code unconditional whenever it compiles on both
  targets, even when only an installed canister calls it.
- Before adding or retaining a `wasm32` guard, identify the shipped Wasm
  build, required behavior or supported consumer/test that fails without it.
  Check with the guard removed and the actual features of that caller. A warning
  in an unsupported host build does not establish a need for a guard.
  Trace through Canic’s own guards to the underlying dependency. Put the guard
  at the smallest boundary that needs it, such as reading the IC clock, acquiring
  IC entropy or issuing an IC call. Keep the surrounding decision logic shared.
  Apply the same rule to generated code, examples and qualification fixtures.
  Avoid native stubs and extra feature flags solely to satisfy the compiler.
- The operator bootstraps Root. Root installs every other managed fleet canister.
  Use Root's retained installation evidence for directory publication. A hub's
  application parentage and its ability to request children are separate from installation.
- Every Canic app uses a Root, mandatory separate versioned Wasm Store and application
  children. Root owns effect authority and retained evidence; Store owns durable
  artifact bytes, immutable releases and pins. Do not grow Root into an artifact
  repository or implicitly migrate retained inline fleets. Cascading discovery,
  subtree operations and singleton/scaling/shard/keyed allocation patterns are
  admitted requirements, with general implementations still pending. Keep allocation,
  placement, parentage and controller authority separate.
- Exclude ICP conversion from Canic; operators fund cycles manually. Application
  frontend integration and Toko deployment integration remain deferred. Toko's
  existing workspace shell is admitted for fleetless definition/build qualification;
  the selected persistence/recovery consumer is a small counter in the fresh
  [demo fleet](docs/demos/demo.md), declared under `apps/examples/counter`. Capture and restore
  are operator-triggered; restore stays fenced until explicit acceptance/reopening.
  The application owns its public counter, readiness and fence. Readiness alone cannot reopen writes.
  `fleet call` signs as the selected user. Journal exact request bytes, resume by observation
  only and block replacements to an uncertain target. Controller membership grants no app permission.
  The profile app is retired from the product; its packages under `qualification/`
  remain regression fixtures for ownership, composition and retained effect paths.
  Apps may have zero fleets;
  initialize apps independently and declare networks only through fleet setup.

## Keeping deployment simple

- Give each deployment decision one owner. `fleet deploy`, `fleet start` and
  individual stage commands should call the same code to decide whether bootstrap
  completed, which placement was approved and whether an interrupted call may resume.
- Match recovery to the consequence. A lost reply to a paid creation requires
  retained evidence before another debit. A missing browser bundle can be rebuilt.
  A developer can explicitly archive a disposable local fleet with `fleet reset`.
  For a compatibility path, name the fleet that needs it, the supported versions
  and the condition for removing it.
- Justify a new CLI option by the operator decision it exposes, a feature flag by
  the supported build that needs it, and a journal file by the failure it makes
  safe to recover from.
- Check the prerequisites for the requested outcome before installation where
  possible. Canic checks the simulator. The app owns its frontend build and
  sign-in setup. For changes to `fleet start --open`, use a demo with empty
  generated directories and verify that both the page and its JavaScript load.
- At release review, use the existing LOC report to inspect production growth by
  subsystem separately from tests. Look for duplicate decisions and extra operator
  steps during fresh deployment, interrupted deployment, local reset
  and restart, and opening the frontend. Treat a routine journey that now requires
  editing a journal or finding a file under `target/` as a regression to investigate.

## Ownership and retained-state contracts

Read the owning contract before changing an operation; preserve its exact authority,
bytes, recovery boundaries and qualified predecessor paths:

| Area | Canonical contract and runnable scope |
| --- | --- |
| Configuration, selection and CLI | [Configuration/operator experience](docs/design/canic-system-design.md#5-configuration-and-operator-experience), [current commands](docs/design/canic-system-design.md#current-command-contract) |
| Creation, funding, interruption and recovery | [Durable operations](docs/design/canic-system-design.md#7-durable-operations-and-uncertainty), [controller graph](docs/design/canic-system-design.md#controller-and-recovery-graph) |
| Whole-fleet and Root maintenance | [Infrastructure canister types](docs/design/canic-system-design.md#infrastructure-canister-types), [Root demo](docs/demos/root.md) |
| Publication, custody and Store maintenance | [Versioned Store](docs/design/canic-system-design.md#per-fleet-versioned-wasm-store), [Store demo](docs/demos/wasm-store.md) |
| Persistence and migration | [Persistent releases](docs/design/canic-system-design.md#13-persistent-releases-checkpoints-and-recovery) |
| Actor composition and suppliers | [Endpoint ownership](docs/design/canic-system-design.md#endpoint-ownership-and-actor-composition), [Blob witness](docs/demos/blob.md) |

- One explicit `PlanAction` owns authority. Preserve historical record codecs,
  approval digests, exact signed attempts and original deadlines. Unknown outcomes
  retain exposure; expiry, funding or missing receipts cannot authorize replacement.
- Whole-fleet operations share effect owners and the journal lock. Permanent child
  identities, Store infrastructure and application slots remain distinct. Cancel
  only before effect preparation and retain revocation; no-change compares retained
  completion rather than fresh network convergence.
- Maintenance preserves complete child/Store custody. Old owners need qualified
  exact-code transitions; never fall back to endpoints omitting retained evidence.
  Reconciliation observes admitted effects without renewing budgets or authority;
  Store uses its restricted recovery contract, not generic advance.
- For new topology formats use a hard cut and fresh installs. Keep the canister type in
  stable storage and verify the addressed type on delivery, including for unnamed
  children. Support upgrades between executables using the new format.
- Reopen state and preserve leases/formats; never initialize after load failure or
  reset consumed authority. Unsupported old executables must refuse newer records.
- Public operation APIs expose typed refusals when callers need to decide what to
  do next. Preserve the original call error across client wrappers so callers can
  distinguish a request that never left from an uncertain remote effect. Format
  errors for people at the CLI or diagnostic boundary.
- Reports, watchers and listings project existing owners. They grant no completion,
  readiness or permission and never sign, reconcile or publish receipts.
- Before Canic 1.0, use `.v1` for versioned Canic-owned Wire contract names.
  Hard-cut superseded contracts. If an old approval could decode under a changed
  contract, give the new contract a distinct domain and test refusal of the old frame.
  Stable allocation keys and supplier-owned protocol versions have their own contracts.
- Canic composes endpoints; Platform owns generic IC entrypoint macros, Wire owns
  codecs and Storage owns checked allocation. Passive protocols remain Host-safe.
  Mounting endpoints never implicitly boots storage, timers or services.

## Packages and qualification

In `apps/examples` and the starter template, declare application queries and
updates with `#[canic::query]` or `#[canic::update]`, or use an existing Canic
endpoint mount. Share a typed Wire contract when a client needs the same
encoding and budgets. Canic owns the Platform entrypoint wiring. Expose reusable
Canic caller guards through `canic::guard`. Application-specific checks stay
with their application and may compose those guards.

Use function-level `#[allow(clippy::needless_pass_by_value)]` on endpoint handlers
and reply encoders when the runtime supplies an owned value. Canic endpoint attributes
apply this allowance for the application.

Fresh counter and Root installations use Storage named leases. Existing retained
images require an explicitly qualified transition. Read the
[current qualification](qualification/README.md#storage-080-adoption) before
persistent-actor work.

Keep the root virtual Cargo workspace, products under `crates/`, fleet components
under `apps/`, and the separate qualification workspace under `qualification/`.
The maintainer-selected exception to package directory matching applies to examples
and the app template. Use `example-` for their Cargo package names. Give apps
unprefixed names and canister slots short names in `canic.toml`. Keep a
single-crate example in its fleet directory, and use short component directories
such as `hub/`, `shard/` and `schema/` in a multi-crate example.
Use Rust 1.100.0 and inherited workspace lints. Runtime and Host dependency graphs
remain separate; do not pull optional supplier runtimes into default applications.

Select the affected cases from the [qualification guide](qualification/README.md).
Use synthetic cycles. Never enable `fault-injection` in live deployments.
`maintenance-candidate` marks qualification builds.

Host selects the registry Store runtime as a `cfg(any())` artifact input. Keep
runtime and protocol versions aligned, including in the runtime archive’s lockfile.

Only explicit setup downloads simulator assets. Use the same `IC_TESTKIT_SERVER_DIRECTORY`
for setup and tests. A successful close records a deletion attempt. Retire probes only
when a qualified product owner covers their failure cases.

When updating Wire or preparing a release, check the latest published IC DB
for the optional database adapter. Adopt the compatible release in both
workspaces whenever possible. Record the concrete blocker if it cannot be
adopted. Qualify the schema mount and Wire inspection of a DB-owned type
together through `bash scripts/dev/test-store.sh db-roles`.

### Supplier composition boundaries

- For Blob changes, follow the [Blob witness](docs/demos/blob.md). Pass captured callers
  unchanged, authorize users before invoking app authority and use one Storage bootstrap.
  Preserve exact attempts through drain, upgrade and explicit activation. Refuse incomplete
  predecessor custody. Host-driven preservation requires separate qualification.
- For Auth changes, follow the [Auth contract](docs/demos/auth.md). Qualify Rust and browser
  selections independently. Keep optional mounts passive, Host imports passive and default fleets
  Auth-free. Preserve ingress caller/time, directional budgets and synchronous rollback.
  Stateful receivers reopen their checkpoint and refresh from Root. Root validates the entire
  enrollment store on reopen, including replay history and revocations that fence receiver reuse.
  Reconciliation is lookup-only. Run headless browser tests with explicitly prepared tools.
- Manifests, locks and qualification records own exact selections and witnesses.

## CLI and developer experience

- `canic.toml` is the only app/fleet source format. Preserve comments when adding
  declarations; journals, signed attempts and `--json` output retain their codecs.
- For config validation errors, identify the offending field and supplied value (or missing field), and state the supported range or conflicting setting. Include the app and fleet when available.
- Group actions under `app`, `artifact` and `fleet`; list subcommands alphabetically and options alphabetically by long name at every help level. Preserve positional argument order. Support `-h` and `--help` before or after a command path at every level. Only `--json`
  is global. Reject context options that the action does not consume. Infer only a
  sole app, then a sole fleet within it; never infer app identity from a child name.
  Keep discovery bounded and share its catalog between listings, selection and edits.
- Start or resume local fleets with the developer’s selected nonanonymous local ICP CLI identity. Use Internet Identity for browser sign-in, including local development. Keep the operator’s signing credentials local to the CLI.
- `make canic` builds and installs on PATH and verifies resolution. User-facing
  commands are `canic ...`, never target-directory paths, PATH edits or aliases.
  Use the prepared default signer; `--icp-bin` is for explicit overrides/fixtures.
- Render tables with `ic-host-text::plain_table` / `bordered_table`; Canic owns columns and wording, the
  supplier owns escaping, widths and alignment. Do not add a formatter alias.
- Do not automatically open browsers, terminals or desktop windows. Serve requested
  previews over localhost and give a clickable `http://localhost:PORT/` URL, never
  a filesystem HTML link or VS Code preview. Keep requested viewers running and
  explain how to stop them. `canic fleet view REPORT`, `fleet status --serve` and
  `fleet status --watch` use localhost; add `--open` only on explicit request and use
  the normal external browser.
- Each user-facing increment includes a few short fenced `sh` examples near the
  current owning release group changelog entry, with prerequisites and effects. Keep launches opt-in.

## Delivery and checks

- From this workspace, “deploy” defaults to Canic. Before starting a release in
  another repository, even when the request names it, ask for explicit confirmation
  naming the target repository and publication destination. Proceed once confirmed.
- A maintainer request to “deploy” authorizes the GitHub release commit and tag
  and crates.io publication of eligible product packages in the selected release group. A live fleet
  deployment requires a named fleet.
- Follow the shared [Toko Tooling release contract](TOKO-TOOLING.md#release-execution-and-recovery).
  Qualify and publish the captured release commit with its committed `Cargo.lock`
  and `qualification/Cargo.lock`. A supplier release or working-tree lockfile
  refresh after capture belongs to the next release. Preserve those edits and
  continue the active release from its original locked inputs.
- Publish only the product packages under `crates/` listed in the Makefile under the repository
  licence, using the shared Cargo publication adapter. Demo and qualification
  packages stay private. GitHub pushes alone do not authorize registry uploads.
- Ordinary changes use focused tests, Clippy and Rustdoc for affected packages/cases.
  Use `make fmt-check` and `make toko-tooling-check` for formatting and snapshot
  agreement. `make lint` aggregates both workspaces' lint/docs/format checks; `make ci`
  is the full local repository gate, reserved for authorized release/full-check
  work. This target does not require waiting for hosted CI completion.
  Tool preparation is explicit: `make install-tools`, then `make tools-check`.
  The formatting hook is installed with `make install-hooks`.
- After pushes apply the shared [post-push review](TOKO-TOOLING.md#post-push-review)
  to the App → Fleets → Canisters model and retained authority/recovery paths.
  Keep deferred findings in existing owning issues or design/qualification notes;
  do not create a parallel debt tracker.
