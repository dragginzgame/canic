# Root and its children

The `canic-retired` package builds `retired.wasm`. Root controllers can list retiring canisters from the first recorded phase until they return to standby. Each row shows the current phase and proof deadline. For a running fleet, status shows public counts from its primary Root. Ready counts only immediately claimable canisters. Retiring counts canisters from the first retirement phase until they return to standby. The two inventory commands require a Root controller PEM and support `--json`. From a workspace with a selected app and fleet, run:

```sh
canic fleet status
canic fleet standby-pool --identity /path/to/controller.pem
canic fleet retiring --identity /path/to/controller.pem
```

## Trust a role from another subnet group

Start with named subnet instances `users_west` and `discovery_east`, the
built Root command codec, a funded controller identity and `jq`. For a new
source, read its installed pair and prepare its stable public key. Review the
exact pair, next revision, group and key before signing.

```sh
source=$(canic fleet role-membership show --subnet users_west --json)
key=$(canic fleet call --subnet users_west --canister root --identity operator prepare-role-key --json | jq '.result.issuer_key')
approval=$(printf '%s' "$source" | jq --argjson key "$key" '.membership.revision += 1 | .membership.pin = {group:"users",key:$key}')
printf '%s\n' "$approval"
canic fleet role-membership set --subnet users_west --identity operator "$approval"
```

Each Root retains its signing key across preparation and upgrade. To replace
a source, enroll a new Root on another subnet with the same Coordinator.
Repeat the commands above for the new subnet and review its own public key.
Existing destinations can then refresh that Root under the same group grant.
After moving the application traffic, withdraw the old Root's membership.
A disconnected receiver may accept its proofs for the remainder of its
five-minute window.

```sh
old=$(canic fleet role-membership show --subnet users_west --json)
withdrawal=$(printf '%s' "$old" | jq '.membership.revision += 1 | .membership.pin = null')
canic fleet role-membership set --subnet users_west --identity operator "$withdrawal"
```

Read the destination Root's current revision. For an empty policy at revision zero,
this approval lets any `user_shard` in that group call role-protected
`discovery_hub` services that admit that caller type.

```sh
canic fleet call --subnet discovery_east --canister root --identity operator read-role-trust
canic fleet call --subnet discovery_east --canister root --identity operator set-role-trust '{"revision":1,"grants":[{"group":"users","caller_type":"user_shard","receiver_type":"discovery_hub"}]}'
```

Each approval replaces the complete policy. Preserve other grants and sort by
group, caller type and receiver type. To withdraw the only grant above, run

```sh
canic fleet call --subnet discovery_east --canister root --identity operator set-role-trust '{"revision":2,"grants":[]}'
```

The receiver refreshes from its installing Root in an application-authorized
update with `canic::topology::attestation::trust::refresh_role_trust(source_root)`.
The returned deadline is exclusive. Queries and updates with
`canister_types` verify proofs locally until then. A refresh observing
withdrawal closes acceptance immediately. Upgrading the receiver clears cached
trust. Async handlers call `attestation.reauthorize()?` after an await before
performing protected work.

## Add a subnet Root

Start with an enrolled fleet, its original deployment journal, the original
operator identity, and built Root and Wasm Store artifacts. Substitute the
actual app, fleet, subnet and identity. On mainnet the guided command reviews
a creation debit ceiling of 2T cycles for Root and 1T for its colocated Store.
After installation it presents a separate approval to enroll the exact Root
with the fleet’s existing Coordinator.

```sh
canic fleet deploy --app APP --fleet FLEET --identity OPERATOR --subnet SUBNET
canic fleet status --app APP --fleet FLEET
```

If interrupted, run the same command in the original workspace. The subnet
reservation retains its original operation. Status reports the additional Root,
Store and enrollment from receipts. Application services have their own placement.

For automation, each review prints the digest for its matching apply:

```sh
canic fleet bootstrap review --app APP --fleet FLEET --identity OPERATOR --subnet SUBNET
canic fleet bootstrap apply DIGEST --app APP --fleet FLEET --identity OPERATOR --subnet SUBNET
canic fleet placement review --app APP --fleet FLEET --identity OPERATOR --subnet SUBNET
canic fleet placement apply DIGEST --app APP --fleet FLEET --identity OPERATOR --subnet SUBNET
```

On a local replica with two application subnets, also pass
`--local-routing-canister PRINCIPAL` on each deployment command. Use an existing
canister on the target subnet. Host checks its placement before sending the local
creation request. The default managed local simulator has one application subnet.

## Build the published Root and its operator client

Every Canic app gets a Root and a separate Wasm Store automatically. Build it with `canic app build --canister root`.
Canic writes `artifacts/root.wasm` and `artifacts/root.client` for every fleet. Auth grants, role keys, standby pools and managed child upgrade hooks
are configured or approved when used.

Canic uses the common workspace manifest of the app's build recipes. When they
span multiple workspaces, or the app has no recipes, it uses `Cargo.toml`
beside `canic.toml`. That workspace must select `canic-root` in its lockfile.
The published Root builds against its packaged Cargo.lock. In Canic's own
workspace, the workspace member builds against the workspace lockfile. A starter
generated with `--canic-source` builds Root and its client from that checkout
using the checkout’s lockfile.

Root addresses each child by its retained slot. The public `child_status` query reports creation or upgrade evidence. A controller can use the replicated `observe_child_status` update for an exact slot and approval. An uncertain creation retains its original attempt and fences replacement.

Root also executes approved snapshot steps and keeps their original outcomes by operation and step. The target stays reserved during the operation. Other children can progress. Replacement at the ten-snapshot limit binds the exact snapshot ID. Reopening application writes after restore requires separate approval. [Snapshot executor qualification](../../qualification/README.md#root-snapshot-executor)

During fleet bootstrap the operator controls Root and hands the colocated Store to Root. Root installs each permanent service from its approved Store release and becomes its sole controller. The initial approval binds the creation debit and permanent services. Adding a declaration cannot amend that approval or release an occupied slot. The [placement contract](../design/canic-system-design.md#placement-ownership-on-fresh-fleets) covers elastic children, payments and original-request recovery.

Preserve the qualified Root and Host for historical inline fleets. For a fresh fleet, use the [Store bootstrap workflow](wasm-store.md#whole-fleet-artifacts).

## Add a child to a completed fleet

For a generated starter with only its original application, declare a second
instance of the same package, then build and plan:

```sh
canic app canister add worker --app starter --parent root --type worker \
  --wasm artifacts/worker.wasm --manifest Cargo.toml --package starter-app
canic app build --app starter --canister worker
canic fleet plan --app starter --fleet mainnet --identity canic-mainnet
```

Review and apply the returned operation with `canic fleet apply OPERATION --app
starter --fleet mainnet --identity canic-mainnet`. Store-backed fleets first return
publication; after applying it, replan for the separate child creation approval.
Repeat apply on that exact creation operation to retain its completion. The
original fleet operation continues to describe its original approved children.
`canic fleet status --app starter --fleet mainnet` includes the additional child.

Finish outstanding work before adding children. Change existing artifacts and
add a child in separate reviewed windows. Replanning an unfinished addition
returns its original schedule and digest, including after expiry; it cannot
authorize a replacement. Later whole-fleet planning includes the added child in
serial upgrades and complete Root maintenance. Each addition consumes one slot under the approved subnet ceiling.

The named `fleet plan --canister` path can also select the added child's next
upgrade. It verifies the explicit target and predecessor module against retained
history, and the explicit Root module against completed maintenance. Store-backed
named plans retain their bound-Store and completed `--release` prerequisites.
Both planners validate the same custody history; switching to whole-fleet planning
returns the identical pending upgrade. Each successor needs the previous upgrade's
retained completion and exact predecessor hash. Both paths preserve every historical approval.

From 0.218, upgrades stop the target and drain callbacks before installation,
then restart it before readiness checks. Expect application downtime during this
window. Stop/start attempts retain the original deadline and are never replaced
after an uncertain outcome. Expiry or a refused installation can leave the target
stopped; retain the operation and its evidence for explicit operator recovery.
An unfinished legacy Host installation without retained stop evidence is blocked.
For a role with upgrade hooks, Root checks the reopened state before calling the finish hook under the original approval.

## Historical mainnet starter

The original starter deployment used a predecessor Root. Its workspace and retained journal are required for recovery. The [deployment record](https://github.com/dragginzgame/canic/blob/004623bd955a18d4bcb8ac2f79aa5a514162b12b/docs/qualification/history.md#mainnet-predecessor-transition-and-subsequent-app-upgrade) identifies the principals, module hashes and observed upgrade. Use the fresh-fleet walkthrough below for a new deployment.

## Try the installed local journey

With a prepared simulator and a selected local ICP identity, run the persistent counter from the repository root:

```sh
canic fleet start --app counter --fleet local
canic fleet status --app counter --fleet local --serve --port 0
```

Open the printed fleet console URL. Ctrl-C stops the viewer. Use `canic fleet stop --app counter --fleet local` to checkpoint the simulator. The next start reuses its journal and canisters. For an app-owned frontend, see the [local frontend contract](../../crates/canic-cli/ui/README.md).

## A fresh two-child fleet

From a Canic checkout, choose an unused project directory. Both children below use the starter package and have independent slots:

```sh
canic app init siblings --source siblings
cd siblings
canic app canister add worker --parent root --type worker --wasm artifacts/worker.wasm --manifest Cargo.toml --package starter-app
canic fleet init mainnet --network ic
canic app build
canic fleet show
```

These commands prepare local declarations and artifacts. To install them, follow the [deployment steps](#deploy-the-generated-application) with this app and a funded operator. Review the creation budget for Root, Store and both children. The initial approval fixes the permanent slots. Additions and upgrades use separate approvals and preserve the original creation receipts.

### Two children with immutable peer bindings

When A and B need each other's principals at installation, configure subnet capacity and refill two empty standby canisters through Root. Bind each empty principal to its permanent service slot with `reserve-child`. The reservation survives a Root upgrade and has no expiry. Its canister continues to consume subnet capacity and cycles. Keep its principal and slot for the later install.

On a fresh fleet with capacity approved, use two consecutive refill approvals. Supply the cycle budget for each canister and an absolute deadline in IC nanoseconds. Take A and B from the replies. If an outcome is pending, repeat its exact request.

```sh
canic fleet call --canister root --identity "$OPERATOR" refill-standby "$ROOT" 0 "$CYCLES" "$DEADLINE_NS"
canic fleet call --canister root --identity "$OPERATOR" refill-standby "$ROOT" 1 "$CYCLES" "$DEADLINE_NS"
```

Reserve each principal at the ordinal that Host assigns its service. In a fresh fleet containing just the two application children, the alphabetically first child has ordinal 0 and the second has ordinal 1.

```sh
canic fleet call --canister root --identity "$OPERATOR" reserve-child "$SLOT_A" "$A"
canic fleet call --canister root --identity "$OPERATOR" reserve-child "$SLOT_B" "$B"
```

Prepare each application's exact init bytes once both principals are known. For A, encode B as its peer. Both definitions can select the same Wasm. Host binds publication receipts to the named canister, so publish those bytes for each name and use that name’s completed publication when planning. Review each operation before applying it. For B, encode A as its peer.

```sh
canic fleet plan --canister "$NAME_A" --root-module "$ROOT_HASH" --release "$A_RELEASE" --install-args "$A_INIT" --reserved-child "$A" --identity "$OPERATOR"
canic fleet apply "$OPERATION" --identity "$OPERATOR"
```

If only A is installed, B remains bound to its slot until an operator approves its installation. The installed fixed-peer test checks both immutable peers and sole Root custody after a Root upgrade between installs. The Relay workload needs a pinned supplier fixture with its install codec and a separately authorized queue, delivery and consumption driver. [Managed Relay qualification](https://github.com/dragginzgame/canic/issues/123)

A definitive management rejection consumes its original creation approval and releases the held subnet slot. An exact replay returns the rejection code. An unknown outcome or unreadable principal keeps the slot issued across restart.

The legacy pool regressions retained pending handoffs and observed uncertain creation without readmission. The permanent reservation uses the same custody rule. An empty canister with an assigned peer identity stays out of standby circulation. [Legacy release regressions at 377fbceb](https://github.com/dragginzgame/canic-legacy/blob/377fbceb3994c9d1f3033979ef4e4ce9e6b85801/crates/canic-control-plane/src/ops/canister_pool/tests/release/mod.rs)

## Inspect the starter inputs

To inspect/build the inputs yourself:

```sh
canic artifact build --package canic-root
canic artifact build --package example-template
canic artifact inspect target/root/root.wasm
```

The last command requires the artifacts retained by `make root-test`. Root and
application bytes are under `target/root/`; those are build outputs, not custody
for a deployed mainnet fleet.

## Deploy the generated application

Build the artifacts, select an ICP operator and fund its cycles-ledger account. From the generated starter directory, deploy interactively and inspect the fleet:

```sh
canic fleet deploy --app starter --fleet mainnet --identity my-operator
canic fleet status --app starter --fleet mainnet
```

Bootstrap binds the network, controller, exact artifacts, creation budget and deadlines. For a fleet declaring pools, placement then binds the installed principals, Store publications and growth grants. Each stage displays its own approval. To automate those same stages, review first and pass the digest it prints to the matching apply:

```sh
canic fleet bootstrap review --identity my-operator
canic fleet bootstrap apply BOOTSTRAP_DIGEST --identity my-operator
# For declared placement pools, after permanent installation
canic fleet placement review --identity my-operator
canic fleet placement apply PLACEMENT_DIGEST --identity my-operator
```

Use the same operator and original journal after an interruption. Reopening an approval preserves its original attempts, spending authority and deadline. Use `fleet status DIGEST` for retained operation progress and `fleet status` for live observations. For a historical standalone journal use its original Host.

### Managed child upgrades

On fresh fleets, the child Wasm declares managed upgrade hooks by exporting both controller-only update endpoints. Root retains the canister type’s policy with the approved Store release. Ordinary children can accept installation arguments and reopen with an empty upgrade payload. Hooked children have a separate attempt number and can also accept an empty upgrade payload. The named child plan accepts `--upgrade-attempt`. Whole-fleet creation and placement grants bind the same hook policy. Whole-fleet convergence directs hooked upgrades to the named plan for the exact attempt and argument bytes.

On fresh fleets with Canic Root 0.280.0 or later, Root records whether the IC definitively rejected an install or the deadline passed after stop and before install dispatch. For either outcome the controller can approve `restart-failed-child` with the exact upgrade, failure and a fresh deadline. Root verifies the stopped child, its previous module and controller set before starting it. A lost install reply remains observation-only.

For a child with maintenance hooks, restart leaves admission closed. Inspect its restart commitment and approve `reopen-restarted-child` with that commitment, the original hook attempt and a fresh deadline. Root verifies the running previous module and its prepared evidence before invoking the finish hook. Exact retries observe the original effect. The recovered service can handle application traffic again. Its failed upgrade stays in the journal, and the current admission rule still requires a successful upgrade before accepting a successor in that slot. [Managed upgrade and recovery](https://github.com/dragginzgame/canic/issues/126)

## Recovery and cleanup

Keep the config, its complete `.canic` directory, the exact artifacts and the original operator identity. A fleet journal contains irreplaceable signed attempts and receipts. Removing local files leaves deployed canisters and charges in place.

| Observation | Operator action |
| --- | --- |
| You need the retained request, phase or failure | Run `canic fleet status DIGEST`, optionally with `--json`. This reads the journal offline. |
| You need current fleet observations | Run `canic fleet status` or `canic fleet status --watch`. Uncertified Root reports can include children absent from this journal. |
| Root reports Ready but the journal lacks a completion receipt | Apply the original digest to verify and retain completion. |
| A supported operation lost a reply after dispatch | Run `canic fleet reconcile DIGEST --identity OPERATOR` against the original network and owner. Keep the original signed attempt and deadline. |
| A whole-fleet approval expired before effect preparation | Explicitly cancel with `canic fleet cancel DIGEST`, then review a new plan. Once preparation starts, preserve the original operation. |
| A creation outcome, refund or custody observation remains unknown | Preserve its reservation and evidence. Expiry, a top-up or a public status query cannot authorize a second debit. |

Keep each fleet’s journal with its own bindings. For a disposable managed local fleet, `fleet reset` archives its stopped or interrupted state after confirmation. The next start creates a fresh fleet.

## Reuse the app in another fleet

From an existing generated project, choose an unused fleet name. These commands
only add and inspect declarations; the second fleet shares the app's type, parent
and Wasm definitions but starts with no canister identities or journal:

```sh
canic fleet init second --network ic
canic fleet list
canic fleet show --fleet second
```

With two fleets, select `--fleet NAME` on each deployment or observation command.
Use the whole-fleet sequence above with `--fleet second` added
to each `fleet plan`, `status`, `apply`, `show` and `call` command. Each fleet has
its own Root, child and default journal. Mainnet apply spends cycles for this
additional deployment; initializing the fleet does not copy the first fleet's IDs
or reuse its approved operations.

## Upgrade the existing child

For a fleet created through the whole-fleet path above, first retain its creation
completion with apply. Edit the generated application's greeting source, then
rebuild and plan from its project directory:

```sh
canic app build
canic fleet plan --identity canic-mainnet
canic fleet apply PUBLICATION_OPERATION --identity canic-mainnet
canic fleet plan --identity canic-mainnet
canic fleet status UPGRADE_OPERATION
canic fleet apply UPGRADE_OPERATION --identity canic-mainnet
```

Use the digests printed by the two plans. The first apply publishes previously unseen bytes. If the artifact is already published, review the operation actually returned. The upgrade binds the child’s existing principal, last completed module, approved successor and controlling Root. It grants no creation debit. Change Root and child artifacts in separate windows.

Root stops the target, verifies the predecessor and sole control, installs the successor, starts it and checks readiness. A failed or expired upgrade can leave the child stopped. For children with managed hooks, restart and reopening admission have separate authorization requirements. Preserve the original journal if installation is uncertain.

Repeat apply on the original upgrade digest to verify completion. A later upgrade needs the retained predecessor receipt. Use the [recovery table](#recovery-and-cleanup) for interrupted work. For a named child, the [published-release workflow](wasm-store.md#deploy-a-published-release) binds the target and predecessor explicitly.

## Root maintenance

For Store-backed children, the same workflow retains every artifact reference,
pin, cache deadline and historical upgrade source. Both executables must support
the complete `observe_root_custody` contract. The preview identifies the Store
and pin count; `--json` exposes the full approved custody. Store code, sole Root
control and subnet placement are checked before and after installation alongside
the child checks. An interrupted completion check resumes the original installation
attempt; it cannot declare success with missing source evidence.

Whole-fleet planning also accepts a Root-only artifact change after creation and
every admitted child upgrade have completed. It preserves the Root/child principals,
controllers, original creation and full upgrade journal. Root and child changes
need separate approvals; pending, failed or uncertain child work blocks maintenance.

For a generated `starter` project directly under this checkout, with a completed
fleet created using the current custody-capable Root, build a reviewed replacement
from the Canic checkout at the intended replacement revision. Build the standard Root and review its module hash.

```sh
canic artifact build --package canic-root --output starter/artifacts/root.wasm
canic fleet plan --app starter --identity canic-mainnet
canic fleet status MAINTENANCE_OPERATION --app starter
```

After reviewing the returned plan, use its digest. Add `--fleet NAME` if needed:

```sh
canic fleet apply MAINTENANCE_OPERATION --app starter --identity canic-mainnet
canic fleet status --app starter
canic fleet plan --app starter --identity canic-mainnet
```

Keep this operator window exclusive: no out-of-band staging, installation or
controller changes. Apply verifies certified Root and child bindings and obtains
a replicated full-journal observation before installation. It retains the exact
signed install, verifies journal preservation afterward, then writes completion.
Resume the same digest after interruption. An expired uncertain install stays
blocked; a new signature, reinstall or automatic rollback is not a recovery path.
Future child plans bind the new Root hash; historical approvals remain unchanged.
The original creation approval may no longer apply against the new Root code;
inspect its historical receipt with `fleet status`.

Both executables must export `observe_root_custody_page` and support the same custody page format. Host checks each slot, creation, upgrade, source and lifecycle binding, plus the current and completed Store operations. A changed observation blocks completion. Older Root images require their original executables.

## Responsibility and bounds

`canic-root` mounts its lifecycle and management endpoints explicitly. It uses
the same `canic-management` engine as the profile fixture manager, with an explicit
`canic_readiness` request that accepts only `Ready`. Each app owns its prerequisite and
fence checks. The independent greeting/probe endpoints remain available to callers;
Root does not use them to infer readiness.

`canic-management-protocol` contains only authority/evidence messages, hashing
and decoding limits. Host tooling and application protocol consumers do not link
the management runtime. Root persists each service journal and its Store delivery metadata under checked Storage leases. It rejects older journal and artifact formats on reopen. Each service retains its original creation and every admitted upgrade approval.

Root obtains a Store pin for the approved release before issuing management effects. For an ordinary permanent child it attaches 1T cycles and requires a 0.5T liquid reserve. An uncertain creation with no retained principal stays blocked. For installation and upgrade, Root verifies the ordered chunks in the Store cache and the approved module hash. It checks the installed module and controller before accepting the application’s readiness reply. The [growth suite](growth.md) exercises these boundaries.

## Remaining work

The generated starter qualifies Root, a separate Store and one application
through one CLI approval. Separate witnesses cover multiple permanent services,
directory delivery and adding a third service to a fleet with live pools.
The starter leaves active-work Root maintenance and general subtree operations
to their own qualification paths. Root maintenance preserves
its authority and child identity; the stateless greeting makes no application
data-preservation claim. Existing mainnet profile canisters are unchanged.
