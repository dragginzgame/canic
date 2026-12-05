# Canic tools changelog

The CLI and Host have shared this release group since 0.288.1. [Earlier combined releases](../history.md)

## [0.304.5] - 2026-12-05

### ✨ Features

- Canic supplies `wasm_store` under Root and lists it before application children. Fresh fleet configs omit the old `store` field from shard pools, worker pools and registries. Existing fleet journals stay with their original CLI.

From the app directory, inspect the supplied slot or build its artifact.

```sh
canic app show
canic app build --canister wasm_store
```

- `fleet call --idempotency-key KEY` lets a script retry an update through the same fleet journal. A retry uses the original operation, signed attempt and reply. Reusing the key with a different method or payload is refused.

From the counter app directory with its local fleet running and the visitor identity prepared, run this twice. Both invocations return the same operation and counter value.

```sh
canic fleet call --fleet local --canister counter --identity visitor --idempotency-key job-42 increment
```

### 🎯 Qualification

- The user-directory client shows the supported ceilings alongside the active Hub limits. Signed fleet calls exercise large seat raises, stale replay, lost-reply recovery and deployment replay after a local fleet restart. [#228 — Hub-owned user-shard scaling limits](https://github.com/dragginzgame/canic/issues/228)

With the simulator and ICP CLI prepared, run the user-directory policy check on a disposable local fleet.

```sh
bash scripts/dev/test-publication.sh installed_shard_limits
```

## [0.304.4] - 2026-12-05

- Fresh shared-shard pools keep their scaling limits on the Hub. They start with one shard allowed and 100 seats per shard. Existing pool state and the old config fields require a fresh-install cutover. On a running user-directory fleet, inspect the retained policy, then allow a second shard on demand.

```sh
canic fleet call --canister hub --identity operator observe-shard-pool shard
canic fleet call --canister hub --identity operator raise-shard-count shard 2
```

- Named upgrades reuse journal headers while checking fleet custody. Guided deployment and managed startup share placement decisions, and local configuration validates install inputs, startup allocations and fixture-issued Auth against the same permanent services.

- Child creation and upgrade share status reply decoding and retained evidence replay. Service installs share operator binding, and the CLI shares retained-plan and partial-report rendering.

- `canic app build` lists infrastructure first, followed by application canisters alphabetically by slot name. Text and JSON use the same order.

With the counter example’s build dependencies prepared, inspect the build summary or its ordered JSON records.

```sh
canic app build --config apps/examples/counter/canic.toml
canic app build --config apps/examples/counter/canic.toml --json
```

- The Host reuses the SHA-256 digest from bounded artifact reads. App builds index child names once, and fleet selection and reporting avoid repeated subnet projections and local state reads.

- App builds read Cargo workspace layout once per selected workspace. Publication reuses the full Wasm digest when checking the approved release and its chunk hashes.

### 🧪 Testing

- The CLI status decoder test checks that a response for an unrelated method is rejected. [Canic #227 — Use a generic wrong method in the CLI status decoder test](https://github.com/dragginzgame/canic/issues/227)

## [0.304.3] - 2026-12-05

### ✨ Features

- Managed local startup can obtain a named issuer’s public key from the application fixture before approving Auth for new pool members. [Fixture contract](../../docs/demos/auth.md#use-an-installed-issuer-during-managed-local-startup) · [Canic #224 — Resolve an installed issuer’s public key before managed local pool Auth approval](https://github.com/dragginzgame/canic/issues/224)
- The existing local fleet Auth list can select permanent services for a reviewed grant and refresh at startup. [Named service setup](../../docs/demos/auth.md#enroll-named-services-during-local-startup) · [Canic #225 — Approve Auth for selected permanent services during managed fleet start](https://github.com/dragginzgame/canic/issues/225)
- A fresh managed local fleet can set `local_service_cycles = { user_hub = 12_000_000_000_000 }` in its fleet table. Each amount is the total allocation in cycles and includes the creation fee on fresh creation. An omitted service retains the standard 1T allocation. The Root, Store and Coordinator remain subject to the aggregate 100T fleet ceiling. Restart verifies the original allocation without re-funding the service. Use a Root that supports custom allocations. [Canic #226 — Evaluate funding named services at creation on managed local fleets](https://github.com/dragginzgame/canic/issues/226)

With a prepared local simulator, selected ICP identity and a fixture implementing `prepare_pool_issuer`, start the fleet and approve its declared pools.

```sh
canic fleet start
```

After an interrupted start, the same command checks the original issuer key and resumes the retained approval.

```sh
canic fleet start
```

## [0.304.2] - 2026-12-04

- Carries the 0.304.1 CLI and Host changes and selects the corrected 0.304.1 runtime release for their Canic dependencies.

The 0.304.1 tag reached GitHub. Its combined publication gate stopped before registry upload.

## [0.304.1] - 2026-12-04

- Inspect a named source subnet’s retained role membership and submit an exact revision to its Coordinator. The [operator workflow](../../docs/demos/root.md#trust-a-role-from-another-subnet-group) covers approval, rotation and withdrawal. [Canic #218 — Support receiver-bound role calls between enrolled subnet Roots](https://github.com/dragginzgame/canic/issues/218)

With an installed coordinated fleet, inspect the source before approving any change.

```sh
canic fleet role-membership show --subnet users_west --json
```

- A matching initial subnet can reuse an original unnamed bootstrap journal. Additional local subnets use the same canonical routing principal for planning and resume. [#220 — Resume local routes with the canonical principal](https://github.com/dragginzgame/canic/issues/220) [#221 — Reuse the original journal for named subnets](https://github.com/dragginzgame/canic/issues/221) Fleet status gives each named Root up to two seconds within the shared snapshot deadline. When that budget runs out, the remaining rows retain their installed Root identities and report that the query was skipped. [Canic #222](https://github.com/dragginzgame/canic/issues/222)

With an existing named fleet, review the initial operation and read the subnet observations:

```sh
canic fleet bootstrap review --app toko --fleet staging --identity operator
canic fleet status --app toko --fleet staging
```

- Declare a routing group once for every matching subnet template instance. Whole-fleet deployment reviews the verified hub principals before activation. Generated directory clients include the local HRW selector. The generated-client check compares wallet assignments with Rust through membership changes and hub replacement. [Canic #223 — Ship and qualify HRW subnet routing for canisters and browser clients](https://github.com/dragginzgame/canic/issues/223)

With a configured coordinated fleet and funded operator, inspect the declaration and deploy interactively:

```sh
canic fleet show --app toko --fleet production
canic fleet deploy --app toko --fleet production --identity operator
```

- Fleet status displays the Store's specific cache refusal when Root retains one.

From a workspace with a deployed fleet, inspect its retained management status:

```sh
canic fleet status
```

## [0.304.0] - 2026-12-04

### 🛠️ Operator tools

- `canic app build` lists selected Wasm recipes alphabetically. `canic fleet show` displays the fleet-wide Coordinator once and groups declared services under each subnet Root. [#215 — Flatten the app build summary and show subnet topology](https://github.com/dragginzgame/canic/issues/215)
- From a configured workspace, `canic fleet show` shows the parent top-up amount and balance threshold on each eligible child’s row.
- Define app subnet templates and deploy named fleet instances with separate Roots,
  Stores, services and placement approvals. The fleet declares its initial instance.
  See the [subnet configuration example](../../docs/design/canic-system-design.md#infrastructure-canister-types). [#214 — Qualify subnet-local registry and Root groups under one Coordinator](https://github.com/dragginzgame/canic/issues/214)
- Both workspaces adopt Toko Tooling 0.48.0 and lock IC DB 0.53.3.

With the example configured, artifacts built and the operator identity funded,
review and deploy all instances interactively, or review one additional subnet offline
after the initial installation and enrollment:

```sh
canic fleet deploy --app toko --fleet production --identity operator
canic fleet bootstrap review --app toko --fleet production --subnet projects_eu --identity operator
```

For a deployed fleet, compare each Root's installed service receipts, ready spares
and active retirements. Select an instance for its tree or a controller-signed inventory.

```sh
canic fleet status --app toko --fleet production
canic fleet status --app toko --fleet production --subnet projects_eu
canic fleet standby-pool --app toko --fleet production --subnet projects_eu --identity operator.pem
canic fleet retiring --app toko --fleet production --subnet projects_eu --identity operator.pem
```

## [0.303.1] - 2026-12-04

### 🧪 Testing

- `make qualification-setup` creates missing parent directories for the selected PocketIC installation. The signer and fleet restart check exercises this on a fresh simulator path.

From the Canic checkout, prepare the simulator for local qualification:

```sh
make qualification-setup
```

### 📦 Dependencies

- Both workspaces adopt Toko Tooling 0.47.7. The tools release locks IC DB 0.53.1, Wire 0.34.9 and Wasm Store 0.15.5 with its matching protocol.

## [0.303.0] - 2026-12-04

### 🛠️ Operator tools

- Local startup and guided deployment share bootstrap polling and certified installation checks. Bootstrap review returns the original creation approval or its verified completion. Browser and terminal reports use the same upgrade phases and unresolved creation warnings. From a configured workspace, inspect current progress with `canic fleet status`.
- Use `fleet show` for declared topology, bindings, frontend and standby policy. This replaces `fleet canister list`. Scripts can read slots from `.config.canisters` in the existing `fleet show` JSON. Fleet planning resolves child installation terms before validation and compares desired artifacts once across fresh planning and resume.

From a workspace with a declared counter fleet, inspect its configuration offline:

```sh
canic fleet show --app counter --fleet local
canic fleet show --app counter --fleet local --json
```

### 📦 Dependencies

- Fleet builds select the Wasm Store runtime and protocol at 0.15.4. Host selects Query Topology 0.110.17. Release preparation uses the standalone ic-cargo-metadata 0.1.4 editor with Toko Tooling 0.47.6.

## [0.302.2] - 2026-12-03

### 🛠️ Operator tools

- Host rejects malformed hexadecimal hashes in deployment evidence. Bootstrap verification reuses Root and Store receipts across children, and upgrade recovery reuses the retained upgrade observation.
- The product and qualification workspaces select IC DB 0.52.9.
- Fleet status groups retained approvals by Root and child slot once per report. The standby query shares the report deadline. Artifact listing checks publication payloads for the selected fleet. Wire inspection checks the build recipes once for the whole app. From a configured workspace, inspect a deployed fleet or check an app’s reviewed contracts with the following commands.

```sh
canic fleet status --app counter --fleet local
canic app check-wire --app counter
```

## [0.302.1] - 2026-12-03

### 🛠️ Operator tools

- Apps with local artifact recipes can add fleets through the CLI. From a checkout containing Miner Pool, the first command below adds a local declaration without deploying it. For an app with built Wire inspectors, the second checks its contract. Name each inspector after its Cargo package with underscores changed to hyphens, followed by `-wire`.

```sh
canic fleet init second --app miner-pool --network local
canic app check-wire --app counter
```

- Bootstrap apply verifies the fleet at the start of each attempt, then checks the specific Store or child before dispatch. Each child requires its own verified publication receipt. Store reconciliation reuses the Wasm it has already verified. Fleet status and inventory share the same rules for identifying retained Store and child plans. Local startup reuses its selected declaration and checks for the simulator executable before the launcher verifies its checksum.
- Local frontend recipes marked `frontend = true` repair missing browser assets when opening either a fresh or retained fleet. Startup reports a missing simulator before building fleet Wasms. Interrupted local fleets receive archive instructions appropriate to their journal.

For a local fleet with a declared frontend and a configured ICP identity, open the application or checkpoint its simulator:

```sh
canic fleet start --app APP --fleet LOCAL_FLEET --open
canic fleet stop --app APP --fleet LOCAL_FLEET
```

- Use placement review after bootstrap for pool fleets. Fleet status automatically observes bound and journaled Roots. Local fleets with pre-stage pool approvals require an explicit archive and fresh start.

```sh
canic fleet placement review --identity OPERATOR
canic fleet status
canic fleet reset --app APP --fleet LOCAL_FLEET
```


- Reuse the verified subnet approval on bootstrap review, avoiding a second pass over its retained Wasms. [Canic #200 — Reuse the validated subnet reservation during bootstrap review](https://github.com/dragginzgame/canic/issues/200)
- Check whether a placement call is already signed in one place and select the required target checks from its Wire method. [Canic #201 — Give placement calls one pre-signing validation path](https://github.com/dragginzgame/canic/issues/201)
- Use one review time to validate placement grants and set the setup signing deadline. [Canic #202 — Reuse one deadline validation result per placement review](https://github.com/dragginzgame/canic/issues/202)
- Reuse the verified bootstrap when reading the retained Root key for attested shard placement. [Canic #203 — Reuse the verified bootstrap when reviewing attested shard placement](https://github.com/dragginzgame/canic/issues/203)
- Report missing or inconsistent placement approval evidence in both review and fleet status, including for added subnets. [Canic #204 — Share retained placement review checks between review and status](https://github.com/dragginzgame/canic/issues/204)

With the original journal and operator for a coordinated fleet, review its subnet approval and the placement deadlines before applying either stage.

```sh
canic fleet bootstrap review --subnet SUBNET --identity OPERATOR
canic fleet placement review --subnet SUBNET --identity OPERATOR
canic fleet status
```

## [0.302.0] - 2026-12-03

### ✨ Features

To start over from a stopped or interrupted managed local fleet, confirm the archive of its simulator and default journal, then start a fresh fleet. Reset prints the archive path and leaves other fleets and the selected ICP identity in place.

```sh
canic fleet reset --app toko --fleet local
canic fleet start --app toko --fleet local
```

With the updated CLI and Root, view ready and retiring counts together on a running fleet. A Root controller can inspect individual canisters.

```sh
canic fleet status --app toko --fleet local
canic fleet standby-pool --app toko --fleet local --identity /path/to/controller.pem
canic fleet retiring --app toko --fleet local --identity /path/to/controller.pem
```

## [0.301.0] - 2026-12-03

Placement review includes the issuer key, scopes and validity window for each selected `pool_auth` branch. After bootstrap, review the grants before approving creation.

```sh
canic fleet placement review --app toko --fleet staging --identity toko-staging-deploy
```

Root controllers can list retiring canisters from the first recorded phase until they return to standby. Each row shows the current phase and proof deadline. Run these commands from a configured fleet with an updated Root and its controller PEM.

```sh
canic fleet retiring --identity /path/to/controller.pem
canic fleet retiring --identity /path/to/controller.pem --json
```

Fleet configuration accepts any number of distinct Auth receiver grants. With the receiver and Root principals bound, review the selected receiver’s grant before applying it.

```sh
canic fleet auth plan --receiver RECEIVER_SLOT --controller OPERATOR_PRINCIPAL
```

An operator can discard an unused placement review from the original journal and
review fresh terms. A prepared step keeps its original approval. Persistent local
fleets can restart after a growth grant expires. Fleet status lists affected pools.
New relative shard and registry windows begin at placement review and require
more than five minutes for signing.

```sh
canic fleet placement discard DIGEST --identity OPERATOR
canic fleet placement review --identity OPERATOR
canic fleet status
```

Demo application Wasms use their declared canister type as the filename.
From the repository root, build and inspect the counter locally.

```sh
canic app build --app counter
canic artifact inspect apps/examples/counter/artifacts/counter.wasm
```

With the original journal and operator, repeat a deployment after an interruption.
Bootstrap uses the approved Wasms even if the build directory has been cleaned.
Local startup and guided deployment share placement approvals. Fleet commands
accept journals larger than 128 operations and validate the selected fleet.

```sh
canic fleet deploy --app APP --fleet FLEET --identity OPERATOR
canic fleet status --app APP --fleet FLEET
```

The counter example includes a coordinated local fleet alongside its plain local fleet.
Fleet status shows the Coordinator above Root as a separate top-level canister.
The CLI uses muted blue for Coordinator, muted teal for Root and neutral grey for Wasm Store in terminal tables. The build table counts all Coordinator endpoints as infrastructure-owned.
With a selected local ICP identity, build and start the coordinated example:

```sh
canic app build --app counter
canic fleet start --app counter --fleet coordinated
canic fleet status --app counter --fleet coordinated
```

From the original operator workspace, add a Root and colocated Store to an enrolled fleet.
The guided command reviews creation and then enrollment. Substitute the target subnet principal and operator identity.

```sh
canic fleet deploy --subnet SUBNET --identity OPERATOR
canic fleet status
```

## [0.300.0] - 2026-12-03

Fleet adoption checks snapshot memory before transferring control. Placement and installation planning reuse the inspected Wasm and its digest. Fleet status checks the upgrade chain once per slot and identifies an exhausted observation budget.

From a configured fleet, inspect its current state.

```sh
canic fleet status
```

## [0.299.0] - 2026-12-03

### 🧪 Testing

Both workspaces select Toko Tooling 0.47.4. Qualification retains IC Relay 0.2.5 for this release.

### CLI

Apps can declare more than 32 named canister definitions and reuse them across
fleets without a combined definition count limit. Multiple definitions
can share the same `type`. From the app workspace, list its definitions:

```sh
canic app canister list --app example
```

A fresh fleet enables its Coordinator with an empty table. The default creation
budget is 1T cycles. Use `cycles = "20T"` for a larger budget. The combined debit for Root, Store
and Coordinator must fit within 100T.
Declaring two distinct placement subnets requires a Coordinator.

```toml
[apps.example.fleets.staging.coordinator]
```

Build its supplied Coordinator, then review and approve
bootstrap and enrollment with the selected operator. The Coordinator and Root
each have the operator as sole controller. An optional `subnet` on the Root slot
selects its installation subnet. Repeating deployment resumes the original approvals.

```sh
canic app build --app example
canic fleet deploy --app example --fleet staging --identity operator
canic fleet status --app example --fleet staging
```

Host checks the permanent Coordinator binding when verifying Root maintenance.
With the local simulator prepared, run the two-subnet enrollment qualification.

```sh
bash scripts/dev/test-root.sh operator_bootstraps_independent_roots_on_selected_subnets
```

Root and whole-fleet creation accept an explicit debit up to 100T.
For a fresh fixed-service fleet, this reviews a 100T total creation debit.
Registry, singleton, shard and worker pool `creation_budget` fields also accept
quoted quantities such as `"100T"`. Each grant can authorize up to 100T in cumulative spending.
The requester supplies cycles when acquiring a child.

```sh
canic fleet plan --app example --fleet staging --cycles 100T --identity operator
```

## [0.298.0] - 2026-12-02

Placement planning reads each dynamic canister Wasm once and uses the inspected bytes for publication. Local startup and staged deployment resolve installed services from the same retained receipts. Fleet status indexes slots and principals once per report and keeps ambiguous principals unlabelled.

With a fleet selected, inspect its status or its machine-readable report.

```sh
canic fleet status
canic --json fleet status
```

## [0.297.0] - 2026-12-02

Host shares registry and worker grant construction, hash decoding and the Root digest used by permanent slots. The CLI resolves each slot plan before dispatch. Fleet status represents a child’s creation or upgrade approval as one choice and preserves the existing JSON fields.

Single-shard fleet planning emits the same `placement_pools` JSON as multi-pool planning. Read the first shard grant from `shards[0]` and its hub routing request from `routes[pool_name]`.

With a configured fleet and bound infrastructure, inspect its proposed grants locally.

```sh
canic --json fleet plan --app toko --fleet staging --identity toko-staging-deploy
```

## [0.296.1] - 2026-12-02

Approvals identify their required signer. Fleet record admission tests change one field at a time from a valid v1 approval. [Canic #179](https://github.com/dragginzgame/canic/issues/179), [Canic #181](https://github.com/dragginzgame/canic/issues/181)

## [0.296.0] - 2026-12-02

Host approvals and JSON plans identify the required principal as `signer`. Controller evidence in canister receipts keeps its original meaning. Finish pending operations with their original tools before switching. Fresh approvals use the new v1 contract and digest.

With an initialized fleet and built artifacts, inspect the required signer before applying the approval.

```sh
canic --json fleet bootstrap review --app toko --fleet staging --identity toko-staging-deploy
```

Include a managed shard slot in `attestation_receivers` and select its type in `receiver_policy`. Its shard pool requires `install_topology = true` and a nonzero 16-byte install nonce. On a fresh fleet, bootstrap prepares the Root key and placement binds it to the approved shard installation.

Review bootstrap with built artifacts. After applying bootstrap, review placement.

```sh
canic fleet bootstrap review --app toko --fleet staging --identity toko-staging-deploy
canic fleet placement review --app toko --fleet staging --identity toko-staging-deploy
```

## [0.295.1] - 2026-12-02

### 🧪 Testing

Exported clients include a Node.js conformance helper to compare the actual request decoded by Rust and an independently encoded reply decoded by TypeScript. [Application CI example](../../docs/wire-ci.md#check-what-rust-receives-and-typescript-reads)

With Node.js 24.9 or newer and the Wasm toolchain available, run the passing and swapped-field fixtures in the Canic checkout.

```sh
bash scripts/dev/test-wire-conformance.sh
```

## [0.295.0] - 2026-12-02

### 🔧 Changed

Rename `application_id` to `audience_id` in fleet receiver policies and explicit Auth grants in `canic.toml`. Keep the existing 64 lowercase hex digits. To check that the CLI can load an updated app declaration, run the following from its workspace.

```sh
canic app list
```

Managed child creation and upgrade approvals always retain the exact argument bytes, including an empty sequence. New action and whole-fleet domains bind this format. Finish or recover existing managed operations and fleet journals with their originating Host. [Canic #172 — Canonical managed approval arguments](https://github.com/dragginzgame/canic/issues/172)

Typed endpoint inspection reports unsupported Canic metadata. Callable exports remain available for unannotated Wasms. [Canic #173 — Consolidate unsupported endpoint metadata diagnostics](https://github.com/dragginzgame/canic/issues/173)

```sh
canic artifact endpoints path/to/canister.wasm
```

### 🧪 Testing

After a successful same-host full publication, a tools release limited to CLI status presentation can use the focused gate. With the prepared simulator, use the usual dry run to see which gate applies and verify the archives.

```sh
make RELEASE_GROUP=tools publish-check
```

Debug Host builds optimize SHA-256 while checking the same retained Wasm bytes. On Linux x86-64 the Store-readiness bootstrap qualification took 80 seconds, down from 253 seconds with the same CLI workflow and simulator.

With both release tags on the same clean commit and the simulator prepared, one publication qualifies and packages runtime and tools together.

```sh
make RELEASE_GROUP="runtime tools" publish
```

Tools publication qualifies the current Root through the shared workspace journey. The chunked-install test verifies the request that Host actually builds. With the simulator prepared, run the journey locally. [Canic #171 — Qualify the current Root](https://github.com/dragginzgame/canic/issues/171) · [Canic #174 — Verify the Host install operation](https://github.com/dragginzgame/canic/issues/174)

```sh
make journey-test
```

## [0.294.0] - 2026-12-02

### 🔧 Changed

Whole-fleet approvals now use the same receiver policy `types` field as `canic.toml`. New receiver approvals have distinct digest domains. Complete or recover previously approved work with its original Host. [Canic #169 — Canonical receiver policy in fleet approvals](https://github.com/dragginzgame/canic/issues/169) With the repository toolchain installed, verify the approval encoding and retained-journal checks.

```sh
cargo test --locked -p canic-host fleet_plan::tests
```

Auth planning requires a Root that exports `change_auth_access`. Host uses a new approval domain and rejects predecessor Auth plans, signed attempts and receipts.

With the prepared simulator, exercise grant and revocation plans against installed Roots.

```sh
make auth-test
```

### 🧪 Testing

The downstream journey verifies the current Root, its client and the consumer lockfile. The Host JSON test covers current service and placement identities. [Canic #167 — Replace the historical Root build](https://github.com/dragginzgame/canic/issues/167) · [Canic #170 — Test current child identities](https://github.com/dragginzgame/canic/issues/170)

## [0.293.0] - 2026-12-01

### 🔧 Changed

Host reads endpoint signatures, limits and ownership from the combined runtime record. Older Canic metadata produces a rebuild diagnostic. After rebuilding an app with the updated runtime, inspect its compiled Wasm.

```sh
canic artifact endpoints path/to/project.wasm
```

## [0.292.3] - 2026-12-01

### ✨ Added

Apps that mount browse can export an `explorerReadPage` adapter alongside their typed client. The fleet console directs browse calls to the signed host page. [Canic #166 — read-only DB browsing](https://github.com/dragginzgame/canic/issues/166)

For an app with a browse-enabled catalog, export its client into a new directory.

```sh
canic app export-wire --app APP --out generated
```

## [0.292.2] - 2026-12-01

### ✨ Added

The fleet console returns to the canic-ui layout: a canister sidebar with endpoint counts and links, request and reply signatures, a JSON editor that accepts pasted replies, `Ok`/`Err`/`Rejected` results with elapsed time and highlighted JSON, a full-canister TypeScript panel, a gateway status indicator and dark mode. Forms unwrap one-element tuples and start required ULID and idempotency-key fields with a fresh ULID. A typed **Canister ID** reaches canisters without a fleet slot, such as shards. Calls remain anonymous.

### ▶️ Try it

With a running local fleet, serve the report and open the console at the printed `http://localhost:PORT/console` URL. Add `--app-port` to link the application’s sign-in page.

```sh
canic fleet status --app toko --fleet local --serve --app-port 5173
```

Request forms need the app’s reviewed Wire inventory beside `canic.toml`. The check prints a candidate path when the baseline is missing or changed; review it before saving it as the baseline.

```sh
canic app check-wire --app toko
```

## [0.292.1] - 2026-12-01

### 🔧 Changed

- `canic db inspect` uses the inspection contract’s frame budget and its help identifies the application-designated store. To see the network and signing options, run

  ```sh
  canic db inspect --help
  ```

- Placement review uses one ordered list of pool grants for both Store publication and Root creation approval. [Canic #158 — Placement steps repeat the same pool list](https://github.com/dragginzgame/canic/issues/158)
- Issuer reservation and role-key preparation share the Root controller and module checks before submitting a signed request. Each validates its own retained reply on retry. [Canic #159 — Root preparations repeat the same call](https://github.com/dragginzgame/canic/issues/159)

## [0.292.0] - 2026-12-01

### ✨ Added

Fleet status reports bootstrap and placement progress. Host exposes the stages on the fleet report.

### ▶️ Try it

With built Wasms and a funded ICP identity, deploy a fresh fleet with its pools
declared in `canic.toml`. The terminal asks for two approvals. Bootstrap installs
Root, the Store and permanent services. Placement publishes the reviewed Wasms
and authorizes future children under the declared budgets and deadlines.

```sh
canic fleet deploy --app toko --fleet staging --identity toko-staging-deploy
canic fleet status --app toko --fleet staging
```

For separate operator review, each review retains its digest locally. Supply the
printed digest to the matching apply command. Reruns reuse the original journal.

```sh
canic fleet bootstrap review --app toko --fleet staging --identity toko-staging-deploy
canic fleet bootstrap apply <bootstrap-digest> --app toko --fleet staging --identity toko-staging-deploy
canic fleet placement review --app toko --fleet staging --identity toko-staging-deploy
canic fleet placement apply <placement-digest> --app toko --fleet staging --identity toko-staging-deploy
```

## [0.291.0] - 2026-11-30

Receiver policy can select a permanent issuer by service name. Local fleet startup resolves its reserved principal before installing the receivers.

## [0.290.0] - 2026-11-30

### ⚠️ Breaking

Canister declarations use `type`, and `canic app canister add` accepts `--type`. The CLI shows a TYPE column. Change canister selection lists in receiver and snapshot policy to `types`, and rename `role_receivers` to `attestation_receivers`. Auth grants still use `role`.

## [0.289.0] - 2026-11-30

### ⚠️ Breaking

Remove `standby_pool.imports` from `canic.toml`. Supply candidate principals to `canic fleet adopt`. The fleet declaration still sets the subnet ceiling, minimum adoption balance and automatic refill policy. Adoption requires a fresh Root with the updated protocol. [Runtime release notes](../runtime/CHANGELOG.md)

### ▶️ Try it

From a configured fleet, use the selected ICP account to adopt an empty, running canister on Root’s subnet. For bulk adoption, supply a file with one principal per line. Use `--previous-root` for spares held by another managed Root.

```sh
canic fleet adopt --app toko PRINCIPAL
canic fleet adopt --app toko --file canisters.txt
canic fleet adopt --app toko --previous-root SOURCE_ROOT --file canisters.txt
```

The command reports each candidate independently. Rerun it after the reported quarantine cutoff to admit eligible spares. Check availability publicly or use a Root controller PEM to see principals and states.

```sh
canic fleet status --app toko
canic fleet standby-pool --app toko --identity controller.pem
```

## [0.288.2] - 2026-11-30

### 🛠️ Operator tools

Apps with an underscore in their Cargo package name can use a kebab-case Wire example. For `user_hub`, both commands prefer `user-hub-wire` and also accept the existing `user_hub-wire`. [#154 Support kebab-case Wire example targets](https://github.com/dragginzgame/canic/issues/154)

From an app with a reviewed Wire baseline, check it and export its client into a new directory.

```sh
canic app check-wire
canic app export-wire --out generated
```

## [0.288.1] - 2026-11-30

### 🛠️ Operator tools

Host and the CLI, including the fleet console, can ship together on their own release schedule. Updating the local CLI leaves installed fleet canisters running their existing code.

Quiet ICP signing now uses the IC Host Process foreground runner. Prompts appear before a newline, and signer output stays separate from CLI JSON. [IC Tooling #21, foreground signer output](https://github.com/dragginzgame/ic-tooling/issues/21)

Inspect the local groups and the installed CLI version with these commands.

```sh
make deps-list
canic --version
```
