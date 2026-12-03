# Root and its children

The `canic-retired` package builds `retired.wasm`. Root controllers can list retiring canisters from the first recorded phase until they return to standby. Each row shows the current phase and proof deadline. For a running fleet, status shows public counts from its primary Root. Ready counts only immediately claimable canisters. Retiring counts canisters from the first retirement phase until they return to standby. The two inventory commands require a Root controller PEM and support `--json`. From a workspace with a selected app and fleet, run:

```sh
canic fleet status
canic fleet standby-pool --identity /path/to/controller.pem
canic fleet retiring --identity /path/to/controller.pem
```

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

Fresh Root builds address each child by its slot, including the first. The public
`child_status` query selects creation or upgrade evidence for that slot. For
upgrades, omit the approval to read the latest entry or supply it to retrieve
the exact retained outcome. Controllers call `observe_child_status` to read a slot’s creation status or the status of an exact upgrade approval as a replicated update. Controller updates stage and reconcile an explicit slot. Root keeps
custody reads separate from application observations. Host retains the original
method names and frames for historical plans with an implicit first slot.

The native Root build type-checks the same management mounts and engine as the
installed canister. For example, `stage_child_creation` checks the actual controller,
decodes its request and stages the child in the engine. Scheduled creation
reaches `management_completion("create_canister", …)` and awaits Platform’s
`Call::execute`. Outside a canister, polling that call yields
`SubmitError::OutsideCanister`; reading the message caller requires IC execution.
If Platform refuses submission before queuing a child creation, Root retains the
original approval and schedules another attempt within its deadline. If a queued
creation has an unknown outcome, Root keeps its issued attempt and fences replacement.
The installed child suite exercises the scheduler with real simulator principals.

Every fresh Root exposes the controller-only `execute_snapshot_step` and
`lookup_snapshot_step` updates. It uses one surviving original-result ledger alongside the existing
Storage records. During snapshot work Root reserves the target and fences whole-fleet maintenance. Other children can proceed. Reopening a restored application requires explicit approval. Each target can hold ten native snapshots. At capacity, replacement requires the exact snapshot ID in the approved request.
See the [executor contract](../design/canic-system-design.md#backup-signing-and-execution-ownership).
The installed local witness is `bash scripts/dev/test-root.sh snapshot::` after simulator
preparation. This is not yet a Backup CLI workflow or an upgrade for existing fleets.

Ordinary fleet plans add permanent services under the fleet ceiling. Root accepts a positive 32-bit fleet backstop. Its placement lists currently hold ten shared shards and eight dedicated instances or workers. The fleet owner sets `subnet_child_limit` and approves the shared ceiling
on Root before raising either pool above two. Existing fleets keep their grants
until the controller explicitly raises them. Root-created infrastructure consumes a child slot. The starter’s Store is created
by the operator and subsequently handed to Root, so it consumes no Root creation slot.
[Installed two-hub placement journey](../../qualification/README.md#runtime-shard-placement)

The generated starter begins with a Wasm Store and one approved Hello World
application; a fresh or completed one-child fleet can include a second application:

```text
Root
├─ Wasm Store
└─ Application
```

Root's controller is the external operator identity. The application's sole
controller is Root. External identities appear as controller metadata, never as
nodes above the canister tree.

Root stores the management journal, artifact metadata and snapshot custody in named stable maps on one backing. Fresh installs and compatible new executables
are locally qualified. Root now uses journal schema 2 and accepts only an explicit
`Ready` response. Schema-1 greeting and existing 0.74 fleet images must keep their qualified old
Root; the new executable refuses those images. A failed Host maintenance install
retains its signed attempt and leaves the target stopped for explicit recovery.
Do not rebuild and upgrade the historical mainnet demo below with this executable.

The generated `wasm-store` child is separate from the permanent application slots.
Whole-fleet planning checks direct application children against the fleet subnet ceiling.
The operator approves the exact initial Root debit. The default accounts for the number of permanent services. A fleet plan can use a larger explicit debit with `--cycles 100T`. An unsupported slot count is reported before reading artifacts or opening the journal. Adding a declaration cannot extend a retained approval; changing or
removing a declaration does not release an existing allocation.
Once initial creation completes, adding a second declaration selects a separate
child approval through `fleet plan`. It consumes the unused runtime identity;
configuration sorting cannot move the original child. Root supplies the fixed
1T creation attachment from its current balance, subject to its reserve check.
This does not renew the original operator debit or provide automatic funding.
Whole-fleet apply completes Store handover/readiness before
admitting either app; the approval includes its separate 1T debit. See the
[Store bootstrap workflow](wasm-store.md). Adding Store to an already retained
fleet remains an unqualified adoption path; the existing mainnet demo below is
unchanged. Fresh fleets with Store publish each application by content hash before
admission; historical inline fleets require their original Root and Host. A changed
Store-backed child with unpublished bytes first needs publication plan/apply, then a separate upgrade
plan/apply. See [whole-fleet artifacts](wasm-store.md#whole-fleet-artifacts).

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

## Current mainnet demo

The maintainer's generated `starter/` project now has a live Root and greeting app.
Root `epxmv-tiaaa-aaaah-awe2a-cai` has completed the qualified predecessor
transition; app `eiwkb-6qaaa-aaaah-awe2q-cai` has subsequently upgraded in place.
From the Canic checkout:

```sh
canic fleet status --app starter
```

The greeting is `Hello from upgraded Canic, team!`. Keep `starter/.canic/` for
recovery. The [journey record](../qualification/history.md#mainnet-predecessor-transition-and-subsequent-app-upgrade)
contains the exact operations, artifact hashes and funding evidence. The creation
walkthrough below is for a fresh project; the existing demo needs no new creation.

## Try the installed local journey

From the Canic checkout, build the CLI and choose an unused directory for a new project.
`make canic` installs the CLI on PATH; all examples use the `canic` command:

```sh
make canic
canic app init starter --source starter
canic fleet init mainnet --app starter --network ic
canic app build --app starter
cd starter
canic app canister list --app starter
canic fleet canister list --app starter --fleet mainnet
```

Initialization writes only local files. `--source` owns a new config inside that
directory and cannot be combined with `--config`. The parent directory must exist;
existing destinations are never replaced. A complete source/config tree publishes
together; errors retain any uncertain staging path for inspection. Generation
neither fetches dependencies nor prepares tools. Keep the generated Cargo lockfile
with your project after the first `app build`; later builds preserve it.

The generated app uses the selected local Canic checkout, with its supplier
selections, compiler and lint policy. Root and Store remain supplied Canic packages.
Canic source aliases resolve to their physical path. If that checkout moves,
update the dependency and Root/Store build paths in `canic.toml`.
No legacy crates.io Canic dependency is selected.

`--output` is a replaceable build input, separate from the immutable artifact
bytes retained by deployment plans. Relative artifact paths resolve beside the
generated config, and its sole app/fleet can be inferred by listing commands.

Back in the Canic checkout, qualify the installed graph with the same generator:

Prepare the simulator once with `make qualification-setup`, then run:

```sh
make root-test
```

This suite explicitly retains inline-custody fixtures for existing fleets. It
generates a standalone app using the CLI and builds its application
and supplied Root through `app build` and the locked artifact builder, then installs
Root in PocketIC, admits
one child, upgrades Root before dispatch, and observes creation and readiness
without another operator mutation. It checks the physical controller sets,
unauthorized admission, a greeting response, exact replay and refusal of changed
authority. Cycles are synthetic; no browser or terminal window opens. The local
simulator stops when qualification finishes.

The same suite also qualifies two children through the runtime and installed CLI: separate
creation and upgrade histories, sibling progress after callback loss, full-budget
artifact custody, shared cycle reservations and preservation on fresh records.
Old allocator images are tested as refused upgrades, not migrations. The CLI fixture covers creation, lost admission replies, separate child
upgrades, maintenance with both full journals, and terminal/HTML views. Untracked
work in either child blocks Root maintenance before installation.

The generated Root/Store/app default has a separate installed CLI witness:

```sh
bash scripts/dev/test-publication.sh fleet_store_upgrade_retains_authority_recovers_and_feeds_root_and_child_plans
```

It initializes and builds all three declarations, deploys the normal Root and
Store, publishes the app and retains completion. It then qualifies interrupted
Store maintenance and subsequent Root/child upgrades using test-only fault code.
It edits and rebuilds the generated greeting source, publishes that new artifact
and verifies the changed greeting directly at the same principal.
An unchanged rebuild preserves artifact identities and the project lockfile.

## A fresh two-child fleet

From the Canic checkout, choose an unused project name. This adds a second
instance of the generated greeting package with its own artifact output:

```sh
canic app init siblings --source siblings
canic fleet init mainnet --app siblings --network ic
canic app canister add worker --app siblings --parent root --type worker --wasm artifacts/worker.wasm --manifest Cargo.toml --package starter-app
canic app build --app siblings
canic fleet plan --app siblings --identity canic-mainnet
```

The manifest and Wasm paths are relative to the generated config. `--manifest`
and `--package` attach the existing build recipe; both require a Wasm output.
Planning retains an approval but has no network effects. Prepare the signer and
fund its cycles-ledger account before applying the reviewed plan. The default
two-child budget is 5T cycles, including Store's separate 1T and 1T attached to
each application creation from Root's allocation:

```sh
canic fleet apply OPERATION --app siblings --identity canic-mainnet
canic fleet status --app siblings
```

Apply again to retain completed outcomes after autonomous work finishes. Two-child
greeting calls select the retained child name with `--canister`; the sole child
remains inferred for the starter. Fleet views remain read-only and open no browser.
Each child retains its serial upgrade history. Change one child artifact at a time,
then use the same plan/apply commands; change Root separately after both complete.
Maintenance verifies complete custody and both children's code/controllers.
The current Root migrates historical positional child records to identified
collections in its original Storage allocations. Approval and pin identities
remain unchanged, but older executables refuse the new stored format. Finish
admitted work and use the reviewed maintenance plan; this transition does not
support downgrading to the pre-migration Root.

The initial approval fixes its names and permanent slots. A completed one-child
fleet can add its second child under a separate approval, as described above;
renaming or removing retained children is refused. This walkthrough does not
change the existing mainnet starter. Fresh Roots allocate permanent service slots on demand.
The installed discovery witness admits nine services, retries the ninth after a Root upgrade, and observes them
from an empty Host journal. The fleet view checks every permanent slot within
its observation budget and reports unavailable observations.

### Inspect a running Toko developer fleet

The Toko harness writes the path to its bound `canic.toml` in `target/dev-fleet.json`. The config carries the gateway, root key, journal location, infrastructure bindings and local artifact paths. Run these commands from a second shell in the Toko checkout while the harness is running. Set `PEM` to the local identity whose public principal the harness accepted in `TOKO_DEV_CONTROLLER`.

```sh
CONFIG=$(jq -er '.canic_config' target/dev-fleet.json)
canic fleet status --config "$CONFIG" --identity "$PEM"
canic fleet status --config "$CONFIG" --identity "$PEM" --json > /tmp/toko-inventory.json
jq -r '.canisters[] | [.installation.canister_type, .canister, .installation.parent] | @tsv' /tmp/toko-inventory.json
```

After creating a Project in the app, repeat the inventory command. For a fleet with one Project, select its principal from Root's installation evidence and inspect the deployed surface. For multiple Projects, choose the appropriate row from the inventory.

```sh
PROJECT=$(jq -er '[.canisters[] | select(.installation.canister_type == "project") | .canister] | if length == 1 then .[0] else error("select a project from the inventory") end' /tmp/toko-inventory.json)
canic fleet status --config "$CONFIG" --identity "$PEM" --canister "$PROJECT" --json |
  jq '{artifact, artifact_error, blob_methods: [.endpoints[]? | select(.name | startswith("canic_blob"))], diagnostics}'
```

Installation evidence supplies parentage. Endpoint details come from a local Wasm whose hash matches the installed module. Diagnostics carry individual observation errors, and a stopped child remains in the inventory. The harness owns simulator lifetime and application account labels (`jq .accounts target/dev-fleet.json`). [Toko handoff producer](https://github.com/dragginzgame/toko-new/blob/ce53109d7e2c0127b8ed1dfb60dc6fad65ab6671/qualification/toko-qualification/tests/dev_fleet/mod.rs)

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

For a new generated fleet, build all three declared artifacts first and prepare the
qualified signer and manually funded cycles-ledger account. From the generated
directory (`cd starter` from the Canic checkout), use your ICP identity name.
Planning reads its public principal; it does not sign. These commands select the generated app and fleet:

```sh
canic fleet plan --app starter --fleet mainnet --identity canic-mainnet
canic fleet status OPERATION --app starter --fleet mainnet
canic fleet apply OPERATION --app starter --fleet mainnet --identity canic-mainnet
```

The preview binds all three artifacts, the network and a default 4T total debit:
3T for Root (including its 1T application attachment) and 1T for Store. It fixes
dispatch/deadline bounds. The child's parent is the typed output of Root creation.
Apply creates Root/Store, hands Store to Root, publishes the application and admits it without
asking for a second approval or editing the original plan. New plans dispatch once
approved prerequisites are ready, within ten minutes of planning. Apply promptly;
bootstrap and publication consume that same window. Explicit future `--execute-at`
schedules still require admission before their dispatch time. Retained plans keep
their original timing. Use the same operation to retain completion:

```sh
canic fleet status --app starter --fleet mainnet
canic fleet apply OPERATION --app starter --fleet mainnet --identity canic-mainnet
```

Replanning unfinished work returns the original operation and deadlines; it never
renews expired authority. After completion, unchanged inputs report no artifact
changes against retained evidence, without signing or refreshing network state. Completed apply checks current code/controllers without signing or
creating again. Status is local evidence; watching never retains completion.
The two steps share one approval digest in fleet views. Original single-canister
journals remain readable. This first fleet path refuses pre-bound IDs, larger
trees and unrelated single-canister plans. Existing-fleet adoption is not
implemented; its own completed child can receive successive upgrades below. Preserve the complete journal and resume the same operation.

### Managed child upgrades

On fresh fleets, the child Wasm declares managed upgrade hooks by exporting both controller-only update endpoints. Root retains the canister type’s policy with the approved Store release. Ordinary children can accept installation arguments and reopen with an empty upgrade payload. Hooked children have a separate attempt number and can also accept an empty upgrade payload. The named child plan accepts `--upgrade-attempt`. Whole-fleet creation and placement grants bind the same hook policy. Whole-fleet convergence directs hooked upgrades to the named plan for the exact attempt and argument bytes.

On fresh fleets with Canic Root 0.280.0 or later, Root records whether the IC definitively rejected an install or the deadline passed after stop and before install dispatch. For either outcome the controller can approve `restart-failed-child` with the exact upgrade, failure and a fresh deadline. Root verifies the stopped child, its previous module and controller set before starting it. A lost install reply remains observation-only.

For a child with maintenance hooks, restart leaves admission closed. Inspect its restart commitment and approve `reopen-restarted-child` with that commitment, the original hook attempt and a fresh deadline. Root verifies the running previous module and its prepared evidence before invoking the finish hook. Exact retries observe the original effect. The recovered service can handle application traffic again. Its failed upgrade stays in the journal, and the current admission rule still requires a successful upgrade before accepting a successor in that slot. [Managed upgrade and recovery](https://github.com/dragginzgame/canic/issues/126)

## Recovery and cleanup

An expired approval can be replaced only before effect preparation. Cancel it
explicitly, retaining the revocation, then review a new plan:

```sh
canic fleet cancel OPERATION --app starter --fleet mainnet
canic fleet plan --app starter --fleet mainnet --identity canic-mainnet
```

Once preparation begins, cancellation refuses. Preserve the original operation;
expiry or a failed read does not prove that no effect occurred.

Back up the config and its entire hidden .canic directory together. Git ignores
the journal; it contains irreplaceable attempts and outcomes. Keep source and
Cargo.lock for future builds, and retain the signer through ICP's identity storage.
target/ and artifacts/ are replaceable build outputs; each plan retains its own
approved Wasm bytes. A never-planned project can be deleted locally. After planning,
archive its evidence first. Local deletion never removes canisters or refunds cycles.

While Root works, `fleet status` automatically follows the Root in the retained
fleet or child plan. No `--manager` flag or repeated apply is required for a progress view:

```sh
canic fleet status
canic fleet status --watch
```

The watch serves `http://localhost:8787/` until Ctrl-C and opens no browser.
Both views query only, retain the plan's exact network binding and check the
reported approval before observing its child. A public report cannot bind the
child to its declared slot or create a completion receipt. These reads consume
none of the 32 retained signed observation attempts. Root reports and reported
child identity remain labelled separately from authenticated deployment evidence.

Host queries permanent service slots through the end of the allocated roster on each selected current Root.
This includes services created through another operator’s journal. Select a
configured Root with `canic fleet status --manager ROOT_PRINCIPAL`; its principal
must already have an exact configured network binding. Confirmed empty slots
are omitted unless a local operation references them. An unavailable observation
appears in the report. Terminal and browser views label occupied slots with
their service position and an unambiguous local name or reported principal.
Application parentage and completion evidence come from their respective owners.

The read-only replicated observation can recover a lost staging response without
re-signing admission. Its fresh signing authority cannot invoke management
effects or extend Root's effect deadline. Up to 32 observation attempts are
retained; an unresolved signed observation blocks rather than being replaced.
Public status queries remain observational and cannot establish child custody.
`fleet status` reads retained evidence without network calls or signatures.
Root code/controller drift blocks apply; keep the journal and original attempts.

For a blocked operation, inspect retained evidence before attempting recovery:

```sh
canic fleet status OPERATION
canic fleet status OPERATION --json
```

Use UPGRADE_OPERATION instead for an upgrade, and keep the same config, fleet
and journal selection. The human view shows Root dispatch counts, request-hash
custody and the retained failure. An unknown creation refund stays unknown;
it is not displayed as zero. Upgrade versions describe the retained management
observations, not a fresh code check. Live observations remain in `fleet status`.

The suggested next step depends on that evidence. Pending work calls for
observation; Ready without a receipt calls for applying the original operation
to verify completion. Issued effects without retained outcomes require review
if fresh observations remain unresolved. An expired or reserve-blocked Root
slot stays consumed; adding cycles does not reset it. Explicit `fleet reconcile OPERATION --identity canic-mainnet` requests recovery
under the original approval on a compatible owner; it cannot renew deadlines or
reset slots. Owner maintenance still requires the qualified controller path.
Status never performs those actions automatically.

The installed CLI fixture creates and installs Root through the public plan/apply
commands, then resolves the child's parent from that completed receipt without
binding an ID into config. It covers admission, lost staging reply recovery,
sole Root control, exact replay, fleet projection and receipt recovery without
another signature. It repeats deployment in a second fleet of the same generated
app, checks separate journals and identities, and refuses cross-fleet apply before
signing. The fixture uses synthetic cycles; this increment has not deployed a new
mainnet Root or application.

## Reuse the app in another fleet

From an existing generated project, choose an unused fleet name. These commands
only add and inspect declarations; the second fleet shares the app's type, parent
and Wasm definitions but starts with no canister identities or journal:

```sh
canic fleet init second --network ic
canic fleet list
canic fleet canister list --fleet second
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

New Store-backed bytes first need publication; copy PUBLICATION_OPERATION from
that plan, apply it, then plan again for the upgrade. Already published bytes and
every fresh fleet publishes its application releases before installation.

The planner resolves the existing child, previous module and exact Root module
from retained completion; no principal or hash needs copying. Review the upgrade
preview before applying. It has no creation debit and preserves the same child
identity. Change Root and child in separate reviewed windows; changing both
artifacts together is refused. Unfinished creation must complete with its original inputs before upgrading.
An already retained upgrade keeps its original bytes and schedule; a different
input cannot replace it, including after expiry or failure.

The named `--canister` / `--root-module` path can also plan a child's next upgrade
from a whole-fleet deployment. It resolves the original runtime slot from retained
creation custody, including the second child, rather than configuration order.
Both paths use the same immutable managed plan, serial history and runtime owner.
Named successors require the latest completed predecessor hash. Whole-fleet
planning resolves it automatically.

Add `--fleet NAME` when the app has multiple fleets. Copy UPGRADE_OPERATION from
the new plan. New upgrades dispatch when ready within the original ten-minute
effect window. Replanning returns that original authority. After dispatch,
repeat the same apply to retain authenticated completion:

```sh
canic fleet apply UPGRADE_OPERATION --identity canic-mainnet
canic fleet status UPGRADE_OPERATION
```

Root checks the old code, sole-controller relationship and canister version
before installation. It retains upgrade intent before dispatch, uses upgrade
mode, and requires replacement code, exactly one version increment and the
application's readiness response before reporting completion. The child keeps
its principal and Root controller. Creation evidence and its receipt remain
historical records; they do not describe the replacement executable.

Root retains each child upgrade separately from its creation. After verified successful completion, edit/build/plan/apply again for
the next change. Each approval is new authority linked to the last completed code,
not a reset of earlier work. Expired, failed and uncertain operations cannot be
overtaken; an uncertain install is never issued again. A lost host admission reply can be recovered through
`fleet apply`'s replicated read. Use explicit `fleet reconcile UPGRADE_OPERATION
--identity canic-mainnet` for supported engine recovery on a compatible Root.
Owner maintenance still requires the qualified controller path. Preserve blocked
evidence; do not delete the journal or reinstall to obtain another allowance.

`fleet status UPGRADE_OPERATION` shows retained upgrade evidence. `fleet status`
and `--watch` query creation and the upgrade selected by the retained plan:

```sh
canic fleet status
canic fleet status --watch
```

With several retained upgrades, the view selects the tip of the completed
predecessor chain and keeps historical operation rows.

The upgrade is shown as not admitted before staging, then its reported phase.
These reports are uncertified and must match the complete approval and network;
an unavailable or mismatched report is UNKNOWN. They share the existing five-second
owner observation budget. Fleets without an upgrade plan receive no upgrade query.
Live Ready does not retain a receipt; repeat the original apply for authenticated
completion. Watching never reconciles or authorizes work, even when a report is
blocked. The localhost view opens no browser and stops with Ctrl-C.
The installed CLI fixture upgrades
one generated greeting while preserving the second fleet and both creation
receipts. It also drives the same whole-fleet flow with a profile manager/worker,
checking private data and owner access after upgrade. `make growth-test` additionally
proves profile data/ownership across a
changed executable, rejected upgrade, callback loss and owner maintenance.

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
