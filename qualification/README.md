# Canic qualification

Fresh fleet qualification always installs a separate Wasm Store. The greeting journey covers Root bootstrap, Store-backed child creation, signed admission replay, publication and upgrade. The publication suite exercises lost replies for named child operations. The profile fixture installs its isolated actors directly in PocketIC for ownership and storage tests. Its managed fleet journey runs in the Root suite. Use the original Host to inspect or complete an approval recorded with the former `controller` field. Current Host approvals bind the required `signer`.


Run the commands below from the repository root. Installed tests use a prepared local
simulator and synthetic cycles. Prepare the simulator once with `make qualification-setup`.
Set `IC_TESTKIT_SERVER_DIRECTORY` to use an existing prepared bundle. Signer and browser
suites have additional prerequisites in their respective guides.

| To check | Run |
| --- | --- |
| Fleet CLI and persistent counter upgrades | `make journey-test`, `make counter-test` |
| Operator-created Coordinator, guided enrollment, cross-Root role delivery, trust expiry after an await and two-subnet recovery | `bash scripts/dev/test-publication.sh staged_deployment`, `bash scripts/dev/test-root.sh operator_bootstraps_independent_roots_on_selected_subnets` |
| Root and Store custody, maintenance and publication | `make root-test`, `make store-test`, `make publication-test` |
| Placement, reserve and worker reuse | `make miner-test`, `bash scripts/dev/test-store.sh sharding`, `bash scripts/dev/test-store.sh directory` |
| Provisioning and role-authorized calls | `bash scripts/dev/test-store.sh user-directory`, `bash scripts/dev/test-store.sh db-roles` |
| Auth enrollment, issuer and browser sessions | `make auth-test`, `make auth-profile-test` |
| Blob and DB composition | `make blob-test`, `make db-test` |
| Wire ABI, endpoint guards and reply rollback | `make check-wire-endpoints`, `make endpoint-test` |
| Linked Wasm cost per scoped endpoint | `python3 scripts/dev/measure-endpoint-size.py --wasm-opt /path/to/wasm-opt` (Binaryen 133, locked Cargo dependencies prepared) |
| Creation, funding and retained artifact experiments | `make effect-test`, `make artifact-custody-test` |
| Profile ownership and autonomous growth regressions | `make profile-test`, `make growth-test` |
| Metrics and notebook examples | `make metrics-test`, `make notebook-test` |

The [qualification history](https://github.com/dragginzgame/canic/blob/004623bd955a18d4bcb8ac2f79aa5a514162b12b/docs/qualification/history.md) records dated results and
inputs. Each runner selects its own cases and features.

## Application-owned IC DB

`bash scripts/dev/test-store.sh db-roles` checks the Wasm dependency graphs of a DB-free stateful Auth receiver, provisioning, and a schema role that must select the same IC DB engine as the product workspace. On PocketIC the schema role populates and reopens both named stores, reads a secondary index and records queries and commits. Failed upgrades with an incompatible schema or a different allocation roster preserve both stores.

## Managed local startup

The CLI test `cargo test --locked -p canic-cli --test local_start` checks anonymous-operator refusal and early frontend-port conflicts. The [installed tool catalog](../vendor/toko-tooling/ci/ic-tools.tsv) pins the ICP CLI for Linux x86-64 and Apple Silicon. Run `make install-ic-tools` and `make ic-tools-check` to prepare and verify the default signer. The product CI matrix runs `bash scripts/ci/test-local-signer.sh` on both hosts. It creates a disposable local ICP identity, uses the default signer for installation, stops and restarts the same fleet, and compares the signed requests and canister IDs. For a disposable local fleet, run `canic fleet start`, stop the fleet, and repeat startup with the same operator. For the managed Toko browser run, prepare the app fixture, start the fleet with the selected ICP operator, and sign in through Internet Identity. Toko’s browser test covers explicit operator nomination, project creation and recovery after the signing window expires. See the [Toko signup instructions](https://github.com/dragginzgame/toko#try-local-signup) and [local qualification evidence](https://github.com/dragginzgame/canic/blob/004623bd955a18d4bcb8ac2f79aa5a514162b12b/docs/qualification/history.md#managed-toko-local-startup-and-sign-in--2026-11-29).

## Root-managed peer installation and recovery

- For two named singletons, Root installs each service independently. Each per-child `--install-args` file contains its own `ServiceInstall` name, role and application arguments. Root publishes the service after readiness. Both canisters can use the local directory to resolve the opposite name. If installation pauses after the first service, resume the existing operation and install the second in its own slot. The first can report ready while peer-dependent work waits for directory delivery. `bash scripts/dev/test-store.sh directory` exercises Root publication, a missed delivery and a subsequent authenticated peer call.
- The installed DB-role singleton test declares its dedicated project as the recurring payer for its ledger. Root installs the project with the DB nonce and operator binding, the project reports ready, and only the installed operator passes funding administration. The project buys and recovers its ledger after a lost acknowledgement. Run `bash scripts/dev/test-store.sh db-roles`.
- Relay qualification uses the exact crates.io release in the qualification lockfile. The directory suite runs a native two-peer test that reopens both Canic storage allocations after a lost acknowledgement. Run it alone with `cargo test --locked --manifest-path qualification/Cargo.toml -p canic-directory-witness --test relay`. The published library archive does not ship the installed demo canister.
- To exercise upgrades through Root and Store, prepare PocketIC with `make qualification-setup`, then run `bash scripts/dev/test-store.sh relay` from the Canic root. The private Canic fixture is derived from the [Relay counter](https://github.com/dragginzgame/ic-relay/tree/v0.2.3/qualification) and builds against the registry release in the qualification lock. The request generator uses the installed counter’s typed contract. The test fills the pending outbox, upgrades both named services, then retries delivery and checks that the counter stays at one. [Installed evidence](https://github.com/dragginzgame/canic/blob/004623bd955a18d4bcb8ac2f79aa5a514162b12b/docs/qualification/history.md#ic-relay-026--2026-12-03)
- For applications that require a peer principal **at install time**, `bash scripts/dev/test-store.sh sharding` reserves two permanent principals for the same Wasm, refuses a swapped target, reopens Root after installing the first peer, and installs the second under fresh approval. The fixed-peer fixture checks both init bindings.
- `bash scripts/dev/test-store.sh db-roles` upgrades a populated Auth-wrapped DB service on a fleet with an active shard pool. Root installs a distinct compatible module with empty reopen arguments. The test checks sole custody, the existing project reservation and authenticated shard lookup.
- `make growth-test` checks restart after IC install rejection and expiry before install dispatch. `make blob-test` exercises a pooled catalog, separate approval to reopen admission, and preservation of the existing asset.
- `bash scripts/dev/test-auth.sh replacement_preserves_subject` checks key rotation, expiry-only renewal, fresh login, retired keys, unrelated issuers, logout, terminal revocation and recovery across Root and receiver upgrades.
- The user-directory pool case approves one branch, stops Root for the first browser sign-in, retries on the original principal, then rotates and revokes the key across a Root upgrade. The DB roles suite covers registry projects and per-project ledgers. The directory suite covers retirement to standby and reuse under another type.
- With PocketIC prepared, run `bash scripts/dev/test-store.sh user-directory` for the installed idle sign-in case. Root creates the shard and the operator supplies its initial grant. After 61 seconds of replica time a fresh browser credential establishes a session and reads the protected account. A second case stops Root after it records the grant, delivers the initial controller trigger to the shard, and restarts Root. Sign-in stays closed during the original attempt window. Afterward a browser can complete the refresh against the same Root. Both cases verify refusal after Root revokes the grant.



## Miner Pool

`make miner-test` exercises the miner’s batch replay across an upgrade and the
installed pool’s growth, parking and reuse under one Root. The Host planner
binds the simulator identities to the example’s named `worker_pools` grant.
The fixture also checks the built worker/reserve exports. The standard Root reopens a retained worker grant across upgrade.
The witness checks production across hub and Root upgrades, outsider refusal
and the four-worker ceiling. A qualification-only Root traps the uninstall callback
after management applies it. The normal Root reopens the issued intent and
the controller resumes the same reset to recover exactly one available spare.
A second installed fleet has two physical slots, one hub and a separately funded spare. Its worker grant permits one live worker. Its requester pays for the spare from the grant’s acquisition budget. Requests for distinct worker ordinals compete for that
spare. Only the next ordinal gets an allocation. The other stays unassigned
until the worker returns through stop, uninstall, an observed
balance refusal, manual top-up and restart. Concurrent hub calls recover the same
principal and management slot at a fresh generation. Root archives the completed journal and the original ordinal stays unavailable. Root reopens before and after reassignment,
the miner rejects an old batch, and the new generation completes work.
The same journey also starts with a worker paid for by its hub grant. Root reopens after release, returns the principal to the fleet reserve, and reuses it. The live worker limit remains in force across reuse.

The reserve case plans an exact fleet policy, fills the initial deficit, claims
a worker, replenishes and exhausts the lifetime allowance. It exercises a named
former Root release, two-hour import quarantine, a Root upgrade, and use of the
imported principal with zero worker creation budget. A later policy approval
can append unassigned surplus after spending expires. The installed Registry
lookup fixture reports a distinct subnet for a surplus canister created on the
simulator’s NNS subnet. Root refuses the import on retry and its inventory stays
unchanged. Stopping a candidate during quarantine blocks final admission. The
simulator restarts it as Root and the same import completes exactly once.
The release case uses the former Root principal as the simulated caller. Its
immediate retry leaves the candidate awaiting handoff. Trying to release another
candidate in the same policy leaves the inventory unchanged.

The two-Root handoff case uses distinct controllers, an actual controller change,
a one-slot source, and upgrades of both Roots. The destination's first custody
observation frees source capacity when the source reconciles. The destination
separately completes quarantine. The directory suite installs two permanent hubs, a shared shard and a dedicated project from four ready spares. Each child records zero create dispatches. The three-service case adds a discovery hub to two existing services, retries all three approvals and checks independent routing for two hubs. The Store dispatch case upgrades the third service while preserving both earlier journals and pins. A separate case assigns the same key in two named pools under one hub and recovers both placements after Root reopens. It also retires and reuses both a newly created shard and a spare-backed shard.
In the latter case the hub routes Bob to a second shard during drain, moves
Alice after fencing her source writes, and recovers a lost move reply after
Alice edits her destination record. Root retains the zero-occupancy evidence
through retirement and reuse of the original principal as a worker.
[Fleet and expected rounds](../apps/examples/miner-pool/DESIGN.md)

## Named service and dedicated instance role issuance

`bash scripts/dev/test-store.sh directory` exercises an installed Root, named hubs,
a dedicated project and a shared shard. The named project hub and its project
request proofs for the accounts hub. The witness checks their signatures against
Root’s public key, the approved role, the original creation generation, and renewal
after each sender reopens. Both refuse the shard-only retirement operation.
The same suite covers shared-shard drain, expiry and copied proofs.

## Native endpoint inspection

`make check-wire-endpoints` builds the default User Directory hub and shard
from their app recipes. Linux PR CI, local CI and release admission use this target to check each actor’s mounted names and call
modes against the callable Wasm exports, then compares the generated per-method
Wire manifests with the [reviewed hub and shard baselines](../apps/examples/user-directory/wire-baseline/user-directory/contracts.json).
These include the routing ID and both request and reply schema graphs. Optional
role-service builds are outside this baseline.

The same target exercises the exported TypeScript client’s request encoding and
reply decoding against a native Rust witness with nested positional fields.
It also compares the exported TypeScript routing selector with the Rust selector
for the same wallet bytes after membership reordering, hub replacement and
subnet addition or removal.
The [conformance example](../docs/wire-ci.md#check-what-rust-receives-and-typescript-reads)
shows how an application can run its own values through that check.

The downstream command and baseline adoption workflow are documented in the
[Wire CI guide](../docs/wire-ci.md). On drift the CLI retains a separate candidate
and reports both paths. For an intentional contract change, review the affected
methods and client compatibility, update the tracked JSON in the same PR, and
rerun the check. CI never updates the baseline.

`bash scripts/dev/test-store.sh user-directory` builds the fleet and runs the installed signup journey. The inspection suite checks a scoped request, a named
contract, Auth and readiness mounts, a recursive request and a nested enum
change. Custom Serde layouts still require application byte fixtures.
[Consumer instructions](../docs/demos/auth.md)

## Database-backed role calls

The `db-roles` suite also installs a stateful Auth receiver with two DB stores
and Blob’s control lease. A matching upgrade reopens the databases, parent
binding and drained Blob service. Adding or removing the Blob key on ordinary
upgrade is refused and leaves stable memory byte-for-byte intact.

`bash scripts/dev/test-store.sh db-roles` installs two DB hubs and one shared
shard through Root and Store. An enrolled browser registers, then requests a
project from its shard. The shard checks the browser’s write permission and
looks up `project_hub` in its cascaded directory. The receiver admits the
shard’s role, inserts an application row, and returns the same ID after a
receiver upgrade and retry. The test also submits missing and incorrect issuer
pins to Root before staging the valid install. The directory witness also calls a named
service from a worker built with role attestation and no database. Run
`bash scripts/dev/test-store.sh directory` for copied proofs, expiry and retirement.
Its async attested receiver holds a reply across the proof deadline. The same
handler increments its counter with a live admission and refuses the expired
continuation before changing that counter.
Toko owns qualification of its project payload, reservation rules and account association.

The installed DB role suite also exercises an Auth-wrapped dedicated instance
through Host planning, Root allocation and registry-only bootstrap. It verifies
an enrolled owner's write and an unrelated account's refusal. A separate
fresh Root reopens the populated allocation before enrollment and returns the
same child for the original key. Run `bash scripts/dev/test-store.sh db-roles`.

The same suite plans a requester-funded singleton from TOML and installs a
DB-backed ledger under the paying project. After the payment acknowledgement
is lost, retries with and without attached cycles recover the original ledger
and receipt. The registry cannot provision the project’s ledger. An enrolled
account reads its original row after upgrade and explicit receiver refresh.
Toko owns the corresponding test with its project and ledger executables.

## Runtime shard placement

The installed `canic-shard-hub` witness fills two shards while retaining routes
and pending reservations in Canic’s stable route index on the hub. Every receiver
hub opens this index during its normal lifecycle. Signup calls
`sharding::routes::assign_shard` with the configured pool, authenticated subject
and write authorization check. Reads call `sharding::routes::get_shard` with
the same pool and subject. Use a fresh hub for this layout.
The first ordinal claims a reserve and the
second creates a canister. It checks replay, full-pool refusal, committed shard
rows, and a local read after hub upgrade with Root stopped.
Run `bash scripts/dev/test-store.sh sharding`.

The native `sharding::routes` tests interleave bounded hub reservations at the Root growth await, replay the input after reopening stable memory, and check occupancy, duplicate subjects, partial results and post-await authorization.

Application child funding is exercised by `bash scripts/dev/test-store.sh directory`.
The installed directory participant contributes one stable key to its existing
bootstrap, initializes IC Timers and opens `canic_management::funding`. The
parent mounts configure, stop and request. The child mounts the balance watcher.
The operator sends the approval to its payer. For Root, the client encodes
`change-child-funding` with a `Configure` or `Stop` variant. The directory
suite checks the Root exports, predecessor-frame refusal and the parent’s funding endpoints.
Installed upgrades must preserve cancellation for a parent-held grant.

`bash scripts/dev/test-store.sh directory` exercises Root availability with two
installed hubs. Each hub requests its first shard while Root is stopped. After
restart, lookup finds no claim for that key. Retrying through the same hub
returns a pending allocation and then its matching ready shard. Once the hub has
received the directory, it can list the acknowledged pool member while Root is stopped again.
The installed assertions check Root as the sole controller of both hub and shard.
The `miner` suite checks the same controller graph for a reserve-backed worker
and a freshly created worker.

Run `bash scripts/dev/test-store.sh sharding` after `make qualification-setup`.
The installed hub uses the public `canic/sharding` feature. Root creates the two
shards through its existing Store pin, creation, installation and readiness
journals. The hub is installed independently and retains its configured Root in
one named cell. The fleet declaration supplies the shard component and its hub
parent. Only the controller can admit the resulting grant. The approved application
init bytes bind the hub principal as owner of each installed database shard.
The test reads each shard's database admission as that principal, checks the operator is
refused and checks the original generation against the argument-bound Store pin.

The witness checks same-key concurrent signup, lost replies, separate shard
principals and generations, pool exhaustion and replay after hub and Root upgrades.
An independently installed copy of the hub calls the same Root for the same user.
The copy sees an empty local route and cannot grow the original hub’s pool.
The large-pool case places 20,000 distinct accounts through the installed
hub, fills each shard while Root is stopped, and retries boundary accounts
after both the hub and Root reopen. Root retains two ordinal
allocations. The hub retains each account's shard. Sharding Roots using the
old account index require a fresh install.
The fixture adds a project registry with a `[registry]` placement declaration to the same fleet, reruns
`canic fleet plan`, and checks that the original shard request is byte-identical.
The controller submits the CLI-generated project creation grant to Root’s `approve_child_creation`. Fleet placement opens the named pool through `canic_open_shard_pool`. Its operator raises limits directly on the Hub.
The fixture checks the topology frame, conflicting grants, unauthorized calls,
upgrade with both grants and refusal to downgrade to the selected predecessor. Set `CANIC_PREDECESSOR_SHARD_ROOT_WASM` to a pre-cutover Root with the capped shared grant to exercise both upgrade directions and verify that a refused upgrade preserves the predecessor’s stable bytes.
With both user slots full, one user submits two project keys through the project
registry. The fixture discards the first reply, retries the key, and verifies two distinct
ready children with the approved project registry as their database owner. The third
key is refused. After the registry reopens with Root stopped, it resolves both completed projects locally. Reopening Root preserves their creation receipts and the user's shard.
The controller then raises both pool counts from two to six under one nine-child
subnet ceiling using the planned Wire requests. The hubs race for the final
slot and replay their keys after Root reopens. Forged funding, extended expiry
and stale count changes refuse. Cross-hub placement requests are refused in both directions. A separate case
approves the project hub first and proves a zero creation budget leaves no claim.
Set `TOKO_USER_SHARD_WASM` to a built Toko user shard to repeat the same installed
CLI journey with its actual Wasm and 16-byte installation nonce. The fixture
hub requests placements and the Toko shard must report readiness and refuse
unauthorized provisioning. Its release and init bytes are approved through the
normal `fleet plan` request. Each run closes its local simulator. From the Canic
checkout with Toko's locked dependencies available locally:

```sh
canic artifact build --manifest ../toko-new/Cargo.toml --package user_shard --output target/toko-user-shard.wasm
TOKO_USER_SHARD_WASM="$PWD/target/toko-user-shard.wasm" bash scripts/dev/test-store.sh sharding
```

Two further cases refuse unauthorized or unfunded growth, and lose Root's create
callback after the effect. The latter permits observation of the original intent
and keeps the second slot empty. Native tests check legacy HRW score vectors, first
candidate tie breaking, and refusal to resolve replaced generations or principals.
Run `make store-test` for these and the other installed Store cases.

### Read a subject's retained destination

```rust
let target = canic::sharding::routes::get_shard(canic::shard_pool!("discovery_shard"), wallet);
```

The result is `None` until an update assigns the subject. The pool-name macro
checks the declared component and parent. The installed directory suite
separately checks acknowledged membership and removal of retired children.

### Provision an account on its assigned shard

The [hub](../apps/examples/user-directory/hub/src/lib.rs) and
[shard](../apps/examples/user-directory/shard/src/lib.rs) are the runnable
implementation. Run `bash scripts/dev/test-store.sh user-directory` with the
prepared simulator. See the [provisioning contract](../docs/demos/provisioning.md) for the hub and shard retry rules.

The scoped reads and async registration use the handler-local `auth` identity.
With a conflicting account ID on the installed shard, registration returns
`BindingConflict` and both stores retain their original bytes. Stopping the
shard returns `ProvisionPending`. Replaying a pending hub reservation against
the populated shard confirms the original ID without rewriting the shard.
During a suspended registration a second browser uses its own read scope. A
late provision acknowledgement after logout or after Root revocation and
refresh leaves the hub's pending row untouched.

The test also upgrades a populated shard under its actual Root controller.
The database bytes and hub route survive. The shard refuses the previous session,
and a freshly signed admission until a controller-triggered enrollment refresh.

## Root snapshot executor

`bash scripts/dev/test-root.sh snapshot::` qualifies the standard fresh Root against a Root-created persistent counter.
Only the injected callback-failure cases install the fault-injection build. It covers exact
execute/lookup replay, one-MiB transfer, upload/load with stopped completion,
populated stable-byte preservation, authority and argument refusal, expiry,
call-cost admission and callback-evidence loss across Root upgrade. While one child is stopped for capture, a sibling reaches Ready. The test fills a child's ten native snapshot slots, observes the IC refuse the eleventh, and replaces an explicitly selected snapshot. Protocol and
ledger unit tests cover full-extent framing, conflicting original bindings,
target-specific reservations and unretained oversized replies. The installed consumer decodes
execute and lookup with `Exchange::decode_response`. A response for another
method, a changed original binding or an oversized inner result fails closed.
The decoder accepts payloads only after the caller authenticates the outer ingress.

The installed directory suite exercises native reader grants and revocation on existing snapshots. Canic #7 owns application fencing and reopening. No
mainnet work or existing-Root layout migration is qualified. Fresh Roots persist snapshot custody by operation and step.

## Storage 0.80 adoption

Use fresh backing for Auth, Blob and Wasm Store with these releases. Re-enroll Auth receivers and obtain new browser credentials.

The [product lockfile](../Cargo.lock) selects the runtime suppliers. The [qualification lockfile](Cargo.lock) selects the tested integrations. Auth, Blob and the DB witness use leases from the application’s storage bootstrap. The separately built Store uses its packaged lockfile. Canic’s shared closed-core encoder is checked against the previous projection for both frame directions, payloads and resource-limit errors. Refusal tests reconstruct the positional frames their frozen Wasms accept. Stable Auth
receivers and the qualification issuer pass the IC canister version to
the supplier when sealing and reopening their checkpoints.

`cargo test --locked -p canic --features storage storage::tests` creates a
directory with lower-level Storage admission and reopens it with Canic under
the same owner and independent prefix. It checks retained IDs and cell bytes,
incompatible budgets, missing or extra names, and out-of-prefix refusal.
`make profile-test` exercises named Wire mounts on an installed actor,
including byte-exact replies, caller rejection before decode, wrong direction
and method, bounded requests, synchronous reply rollback and an async worker check.

The installed children discovery test fills nine service slots, reopens Root, retries the ninth, discovers every principal from an empty Host journal, and refuses a tenth under a nine-child ceiling. The installed storage reopen case damages the Root metadata tag and allocation backing and checks that refused upgrades preserve the original Wasm and bytes. The native row-table test below inserts 80,001 synthetic child journals, replaces one, and reopens the table. The installed scheduler case queues 70 children, upgrades Root, and holds all four execution slots at outbound Store calls. Releasing one reply lets another child complete while three calls remain outstanding. An expired child issues no effects. The 80,001-row native test covers storage reopen only.

```sh
cargo test --locked -p canic-management --all-features eighty_thousand_child_journals_reopen -- --ignored
```
The installed sharding journey grows a fresh Root through shared and dedicated
child allocations and checks their identities after upgrade.

Fresh counter and Root installations use Storage named cells. Application codecs retain
their payload bounds. Storage owns directory encoding and allocation. Keep deployed
0.76 records with their qualified executable until a physical-image migration is qualified.

The DB suite checks populated and refused upgrades and damaged storage. The Blob
suite checks fresh composition, the managed fleet journey and refusal to upgrade
the populated 0.100.6 catalog. The predecessor retains its stable bytes, management
report and surviving asset. [Storage decision](https://github.com/dragginzgame/ic-storage/issues/8)

## Persistent local fleets

After `make canic` and `make qualification-setup`, run `bash scripts/dev/test-local-fleets.sh`. Two declared fleets start simultaneously. The counter fleet deploys and increments, stops while its sibling remains running, and reopens its original Root, Store, child and value. It then archives the populated fleet, installs it again, and checks that its counter starts at zero while the sibling stays running. The test stops both simulator processes on exit.

## Qualified baseline

The CLI journey installs and upgrades the stateless greeting witness at the same principal.
The counter checks persistent state, write fencing, failed-upgrade rollback and refusal to
reinitialize damaged storage. The managed variant publishes through Store and upgrades
through Root. Run `bash scripts/dev/test-publication.sh counter_managed::` for that path.

The CLI journey builds the supplied Root and its native client from a generated downstream workspace using the selected Canic checkout. It inspects the current update exports, compares the reported Wasm size with the built file, executes the client’s role-key encoder, and verifies that the consumer lockfile stays byte-identical. To run that case on its own after
`make canic`, use `bash scripts/dev/test-locked-root.sh "$(command -v canic)"`
from the repository root.

Auth tests exercise distinct receiver grants, enrollment, issuance, recovery and logout.
Run `bash scripts/dev/test-auth.sh single_root` to upgrade a fresh Root with an active receiver and a revoked receiver. The active session retains its original TTL and the revoked receiver stays revoked. Run `bash scripts/dev/test-store.sh root-maintenance` for Host replacement of a Root holding both a revoked grant and a stopped Store operation.
Run `bash scripts/dev/test-auth.sh known_login_capacity` for signed admission at
a 48-row limit, refusal after upgrade and reclamation after expiry. After that
command prepares the Wasms, run the larger checkpoint cost measurement explicitly
with `cargo test --locked --manifest-path qualification/Cargo.toml -p canic-qualification --test auth large_login_checkpoint_cost -- --ignored --nocapture` (10,000 rows).
The installed browser and Blob suites select `profile-state` for independent readback of
persisted application rows. Blob also checks that catalog and reference changes roll back
together, and that reopen requires activation of the matching maintenance attempt.
[Auth](../docs/demos/auth.md) · [Blob](../docs/demos/blob.md)

Store tests cover retained pins and cache delivery, stopped owners, interrupted handovers
and upgrades. The publication runner exercises the operator CLI and signer and records
cold and warm publication measurements under `target/publication/`.
[Store qualification and operator commands](../docs/demos/wasm-store.md)

## Coverage retained from the initial experiments

The first retirement review keeps every effect scenario because the product
fixtures do not yet replace all of their obligations:

| Coverage | Why it remains |
| --- | --- |
| Creation dispatch, callback-write and later-message traps | Isolates each IC commit boundary; product growth covers a narrower set of interruption points |
| Direct-cycle funding, rejected recipient and refunds | Root qualifies recurring deposits into a ready named service. The probe retains rejected-recipient and refund interruption coverage. |
| Failed/successful owner upgrade with empty, successful, rejected and uncertain journals | Preserves the combined creation/funding rollback matrix |
| Retained artifact, occupied target, lost upload/install replies and maintenance | Proves install-only behavior on a pre-existing target; product growth creates its own target |

The separate native M0 harness has been removed; all tests now share the native
qualification package. The two probe implementations remain intentionally
isolated. Delete one only after product regressions cover its remaining cases.
The [Root guide](../docs/demos/root.md) covers ordinary two-child deployments.
The [runtime placement witness](#runtime-shard-placement) covers shared shards and dedicated projects under one nine-child subnet ceiling. Dated decisions and measured results
live in [qualification history](https://github.com/dragginzgame/canic/blob/004623bd955a18d4bcb8ac2f79aa5a514162b12b/docs/qualification/history.md).

## Management-effect boundaries

After `make qualification-setup`, run `make effect-test` for creation, funding and executor maintenance, or `make effect-maintenance-test` for maintenance alone. The probe uses synthetic cycles on a local simulator. It checks that maximum retained evidence fits the Wire status frame and exercises five commit boundaries.

| Scenario | Observation required |
| --- | --- |
| Trap after enqueue, before dispatch commit | No new canister; intent and reservation roll back |
| Trap before recording the returned principal | One new canister; committed intent remains without a retained principal; another attempt is blocked |
| Write principal, then trap in the same callback | Same uncertainty as the preceding case: the write was not a commit |
| Commit principal, then trap in a separate self-call | Principal and original outcome survive; replay returns that evidence without creating another child |
| No injected fault | Creation evidence and controller assignment are retained; replay has no creation effect |

The creation probe attaches 2T cycles. The funding probe deposits up to 1T into a live or deleted recipient. On rejection it retains the code and refund. A lost callback keeps the original exposure reserved. The harness uses independent counts, controllers and balances to detect duplicate effects. The executor may reconcile only from its own admissible evidence.

The maintenance case stops the executor after messages settle, attempts a trapping upgrade and then installs a compatible successor. Both journals, identities, controllers and outstanding exposure must survive. Replaying the original approval must neither create another child nor credit the recipient twice. These cases use fresh executors and a fixture-owned stable page. Production Storage migration and upgrades with callbacks in flight require separate coverage.

## Artifact custody without the operator

Run `make artifact-custody-test` with prepared PocketIC. An executor retains one approval binding the worker principal, Wasm, module hash and dispatch time. After the executor upgrades, a timer uploads one chunk and installs the worker while the operator is absent.

The four cases cover success, lost upload and install callbacks, and refusal to overwrite installed code. A lost upload stays blocked even when the harness sees the chunk. A lost install can reconcile from module hash and sole-controller evidence. Exact replay must preserve the attempt count.

The fixture uses a pre-created worker, the artifact bound declared by `canic_artifact_probe::MAX_WASM_BYTES` and raw stable backing. Use the Root and Store suites for production custody, multi-chunk publication and child readiness. Run `make artifact-custody-clippy` and `make artifact-custody-doc` for the probe’s static checks.

## Checks and evidence

| Installed guarantee | Focused runner |
| --- | --- |
| Two pending children retain distinct approvals across Root maintenance | `bash scripts/dev/test-root.sh children::` |
| Unsupported or corrupt Root images refuse reopen before writes | `bash scripts/dev/test-root.sh storage_reopen::` |
| A failed Root upgrade preserves the old executable and signed attempt | `bash scripts/dev/test-root.sh predecessor::` |
| Store handover readiness and custody survive interrupted calls | `make store-readiness-test`, `bash scripts/dev/test-store.sh custody` |
| Publication resumes the original approval and reuses immutable releases | `bash scripts/dev/test-publication.sh bootstrap_store_then_publish_resume_and_retain_versions` |
| CLI deployment binds the issuer key into the approved fleet installation | `bash scripts/dev/test-publication.sh role_fleet` |
| Profile retains private ownership, capacity, discovery binding and state through upgrade | `make profile-test` |

Frozen Wasms are actual test inputs. Their [provenance and digests](canic-qualification/fixtures/README.md)
identify the predecessor each test needs. Simulator lifecycle checks can be selected with
`cargo test --locked --manifest-path qualification/Cargo.toml -p canic-qualification --test server`
after simulator preparation.

## Application-owned growth journey

`make growth-test` composes the real profile worker with a one-slot manager,
IC Storage, IC Timers and a fleet Wasm Store. The fixture publishes the
worker module and admits a Store-backed creation. Root creates and installs the worker
without another operator command. The suite exercises five interrupted creation
phases, serial upgrades, callback loss, exact replay, expiry and insufficient reserve.
For upgrade expiry the simulator crosses the deadline before stop and again
in a separate case after verifying the installed replacement but before start.
It checks the retained phase, attempts, request digests and the worker’s
actual running state and module hash.
It verifies the original child identity, retained requests, subnet canister counts
and private profile state across recovery. All cycles are synthetic.

See the [growth guide](../docs/demos/growth.md) for the installed fixture.

## Typed database composition

The legacy bootstrap regression at `377fbceb` in `crates/canic-core/src/memory_bootstrap_tests.rs` checks host hook installation. The current predecessor-roster check uses the IC Storage directory. The installed DB-role witness upgrades a populated Auth/DB/Blob receiver with no copy target, admits one empty target, and reopens the successor. It rejects the ordinary successor before admission, a mismatched supplier roster, and a second admission. Rejected installs preserve stable bytes. Run `bash scripts/dev/test-store.sh db-roles`.

The installed schema-transition witness reserves both named allocations on fresh install. It populates the source, freezes writes, copies a bounded batch, and resumes the same transition after upgrade. A different transition identity, unauthorized advancement, early publication and ordinary source reopen are refused. After validation and publication it reopens the indexed destination twice and verifies the three original rows.

The installed DB witness also exercises the shared `canic_metrics` query. It reads
commit and failure counts before upgrade and observes the reset after reopen.
In the supplier-enabled fixture it observes one completed one-shot job and two
fresh entropy requests (one success and one refusal while suspended). Run
`make db-test` for those populated sources and `make metrics-test` for the
controller guard, Root client selections and absent recorders.

`make db-test` selects only `canic-db-witness`. The application declares its own
`Item` schema, stores the installation owner separately, initializes IC DB
explicitly and exposes its own guarded `list_rows` query and `insert_rows` update.
It opts into the separate `canic_db_inspect` query with
`canic::mount_db_inspection!(authorize = authorize, inspect = inspect)`.
The mount requires `endpoints`. Clients can use `canic::db::inspection` with
`default-features = false`. The unit request for `method_id("canic.db.status.v1")`
returns the executable schema fingerprint and ordinary admission of `app.db.v1`,
including its incarnation when readable. The signed inspection test puts this
store in maintenance while `app.secondary.v1` remains readable.

The schema-role fixture additionally opts into the guarded `canic_db_browse` query.
The db-roles test uses the generated Explorer transport and an Ed25519-signed query
to page across an upgrade, select a second store and follow an exact key. It checks
the hidden fields, unknown entity, excessive request and invalid cursor refusals.
The local-only schema role exports no DB query. See the
[consumer mount and host wiring](../README.md#browse-database-rows-with-explorer).

When IC DB next adopts Canic, its maintainer can migrate the supplier’s
mixed-lifecycle fixture by naming its application queries and updates, preserving
their guards and reply budgets, and mounting inspection only if the fixture
exercises that query. The installed Canic witness demonstrates these steps.

Each DB-backed role selects one engine. The db-roles integration checks the mounted exports and runs a generated client against the installed catalog. It compares both directions of the original identifier and cursor frames, then uses the returned continuation to read the next catalog row. Run it with Node.js 24 and prepared PocketIC. The cursor query doubles the default byte budget for requests and replies while inheriting the allocation, node and depth limits.

```sh
make qualification-setup
make db-test
make db-clippy
```

The installed test checks authorization before malformed decoding, wrong
method/direction and oversize refusal, atomic batch conflicts, sparse empty pages,
cursor binding, populated upgrades, reply-encoding rollback, frozen ordinary access,
supported cancellation and incompatible-executable refusal without changing stable
backing. A rejected upgrade preserves the prior module, stable bytes and a live
query cursor. Empty and corrupt storage directories both refuse upgrade without
changing the supplied bytes. The compatible executable reopens all seven rows. Normal Wasm excludes the private fault/maintenance
entrypoint. Requests bound results to 1–3 and candidates to 1–4, with 1 KiB post-fetch
output and a 64 KiB frame envelope; writes contain at most four rows. These are
application witness bounds, not new engine limits.

The managed test in `make db-test` builds the CLI from the checkout and uses
it to deploy a DB child through separate Root and registry Wasm Store actors.
The qualification-only `managed-fixture` build pins a synthetic application
user for Root's empty install argument. DB readiness reports whether the stored
schema opens for ordinary access. The test populates two rows, publishes a
replacement, and traps Root's install callback after the replacement commits.
A fresh CLI invocation reconciles the original approval, signed request and
single install attempt. The child advances one executable version, retains its
stable bytes and both rows, denies Root's application query, and admits the
original user's next write. These runs use local synthetic cycles.

`target/db/` retains the source archive, lockfile/compiler, Cargo artifact records, selected
feature graphs, normal/fault/incompatible Wasm and installed run log. Simulator setup is
explicit and uses the existing `IC_TESTKIT_SERVER_DIRECTORY` selection. This
qualifies typed composition, not arbitrary remote queries, production authority
storage, full migration orchestration or a deployed-database CLI. All database
semantics remain in IC DB; permission and any tenant/row restrictions remain in
the application. Mounting adds no initialization or lifecycle hooks.

### Retained application store

The database declaration selects the IC DB canister schema:

```rust
canic::mount_db!(schema = toko_schema::canister::user_shard::UserShard);
```

Select `canic/db-store` to use this mount. Include `database::keys()` in the
application's Storage bootstrap. Call `database::attach(&host, Some((nonce,
principal)))` on install and `database::attach(&host, None)` on reopen.
`db!().get::<User>(id)` routes to the store declared for `User`.
The [two-store witness](canic-schema-role/src/lib.rs) uses ordinary lifecycle
hooks. Its installed upgrade and rollback test runs with
`bash scripts/dev/test-store.sh db-roles`.

The installed User Directory suite upgrades the populated hub and shard, checks both refuse reads
before refresh, and reads the same route and ID with their original sessions
after refreshing each receiver. Run `bash scripts/dev/test-store.sh user-directory` after testkit
setup. [Auth lifecycle](../docs/demos/auth.md)

The User Directory adds a receiver lifecycle beside its database declaration.
For a shard with an existing parent cell, keep its original storage policy:

```rust
canic::mount_receiver_lifecycle! {
    parent_storage_key = "toko.user.shard.hub.v1",
    authority = "user_shard",
    prefix = "toko.user.shard.",
    auth_read = "read",
}
```

This lifecycle attaches the database and retains the parent principal from
the approved topology envelope. Declare the parent once in `canic.toml`.
The storage key identifies the cell where that binding survives upgrade. When
the prefix is the authority followed by a dot, omit `prefix`. This example
keeps a custom prefix because its existing keys use that namespace.
The hub's receiver lifecycle selects its retained `config_key` and page
budget, and restores its routing Root. Both layouts keep their Auth policy,
readiness check and strict reopen behavior. Adding a store to an installed
directory requires migration.

Use `mount_db!(schema = …)` for compiled canister schemas, including when the
application owns its lifecycle. For a custom store with an explicit allocation
key and schema function, declare the store directly. For a populated custom
store, preserve its original key, schema and install incarnation. Switching
to the schema mount changes how the roster and fresh incarnations are derived
and needs a qualified upgrade for that application.

```rust
canic::declare_db_store!(pub(crate) mod users,
    key = super::DATABASE_KEY, schema = super::schema);
```

Keep the application's existing Storage bootstrap and hub cell. In the lifecycle
hook, pass `Some(original_incarnation)` on install and `None` on upgrade:

```rust
users::attach(&host, incarnation);
```

An authorized handler obtains a handle with `users::session()`. It can read with `session.get::<User>(id)?` or commit a batch with `session.commit(batch)?`.
The application computes the incarnation only on install. A Storage or DB refusal
traps the lifecycle message. The helper exports no endpoints. Applications that
need to inspect a fenced database can handle IC DB's open result directly.

`make db-test` includes a populated supplier-created predecessor and checks
allocation IDs, adjacent bytes, strict reopen and schema refusal. The
[installed Toko shard test](https://github.com/dragginzgame/canic/blob/004623bd955a18d4bcb8ac2f79aa5a514162b12b/docs/qualification/history.md#retained-toko-shard-store)
also checked hub-only admission across a Wasm upgrade.

### Threshold browser issuer

`make auth-test` builds the `threshold-issuer` witness against the published
Platform Runtime 0.23.31 and Protocol 0.3.12, then exercises it on a disposable
PocketIC application subnet and signing subnet. Root controls the canister. The
operator named at install approves the key and per-signature fee cap.

To run just the threshold case with the local simulator prepared:

```sh
bash scripts/dev/test-auth.sh threshold_credentials
```

Run `bash scripts/dev/test-store.sh sharding` to compare both growth choices from a checkpoint with 100 reservations. The installed Hub closes an empty shard while Root is stopped, preserves a pending write across a Hub upgrade, and resumes it on its original shard. The suite checks one paid allocation under concurrent signup and verifies that a refused predecessor upgrade preserves the original stable bytes.

Run `bash scripts/dev/test-publication.sh installed_shard_limits` with the prepared simulator to start a fresh user-directory fleet. The operator raises the seat limit to 150,000 and then 200,000 through signed fleet calls. The Hub refuses the older limit on replay and reports its retained limits after a fleet restart. No users or shards are needed for this policy check.

Run `bash scripts/dev/test-publication.sh installed_pool_issuer` with the prepared simulator to check fresh local creation allocations for named services, installed-issuer resolution for pool and named Auth grants, and recovery across an interrupted receiver refresh. It verifies original signatures and rejects changed issuer keys, permissions or creation allocations. The `dispatch` Store suite separately exercises a reused standby, the single startup top-up and Root upgrade.

Run `bash scripts/dev/test-publication.sh staged_deployment` with the prepared simulator to exercise separate bootstrap and placement approvals through the CLI, including Store publication, registry configuration and replay. The same test deploys registries on two named subnets using one Coordinator and issuer. The first project remains writable while the next subnet bootstrap is interrupted after its Root installation. Replay uses the retained Root. With the Coordinator stopped, the second registry creates its project and ledger, and the original project continues serving writes. The test checks their placement, controllers, project writes and the issuer guard on each ledger. The west Ledger then calls a fixture Discovery Hub for a wallet route and sends the hint to the selected Discovery Shard on the east subnet. An anonymous query observes the wallet only after both receivers refresh the group grant. The Shard refuses a proof addressed to the Hub.
