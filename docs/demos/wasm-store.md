# Versioned Wasm Store

Canic supplies a Root and a separate Wasm Store for each managed subnet Root. Host builds Store from the registry runtime archive and its packaged lockfile, using the matching passive protocol. On fresh bootstrap the operator installs Store on Root’s subnet and hands control to Root. Root publishes approved releases and installs managed children. The Store owns immutable manifests, bytes, quotas and pins. [Supplier repository](https://github.com/dragginzgame/ic-wasm-store) · [Store design contract](../design/canic-system-design.md#per-fleet-versioned-wasm-store)

Use a fresh Store for the stable-format cut from 0.14.x to 0.15.0. Operations retained by an older pair stay with their qualified executables. The [historical transition record](https://github.com/dragginzgame/canic/blob/650c89827f2026890bd45fee92a7acae8ac81849/docs/demos/wasm-store.md) identifies the earlier formats and installed rollback cases.

## Removal and exact restoration

Use one canonical fleet journal and the current Root/Store executables. Removal
currently selects an independent publication operation, not a nested bootstrap
publication. Store pins still refuse removal. Before planning removal, Host requires
all known matching publication mutations (including nested ones) to have exact
successful replies and expired dispatch windows. An absence observation or expired
request alone cannot settle an ambiguous call.

```sh
canic fleet artifact list --app starter --fleet mainnet --details
canic fleet artifact plan-removal PUBLICATION_OPERATION --action delete --app starter --fleet mainnet
canic fleet status REMOVAL_OPERATION --app starter --fleet mainnet
```

Planning sends nothing. Review the exact Root/Store/code/content bindings, then
apply with `canic fleet apply REMOVAL_OPERATION --app starter --fleet mainnet --identity canic-mainnet`.
Use `--action cancel` instead of `delete` for an incomplete upload. Repeated
planning retains the same approval; apply/reconcile keep the same signed attempt.
Even a retained refusal cannot authorize a fresh mutation. Unresolved outcomes
remain blocked; this path has no automatic repair or replacement authority.

After the successful original reply is retained **and** its dispatch deadline has
expired, retain a new same-content restoration approval:

```sh
canic fleet artifact plan-restoration REMOVAL_OPERATION --app starter --fleet mainnet
canic fleet status RESTORATION_OPERATION --app starter --fleet mainnet
canic fleet apply RESTORATION_OPERATION --app starter --fleet mainnet --identity canic-mainnet
```

Restoration uses the publication owner and links the exact removal in its digest.
It cannot change label, bytes, network, controller or reviewed Root/Store code.
Every known removal of that label must be a settled, expired ancestor. Old
publication receipts remain historical evidence; resuming their approvals cannot
restore content. Restoration reads its predecessors from the fleet journal.
This cannot coordinate a second journal or privileged calls made outside Canic.

`bash scripts/dev/test-publication.sh cli_removal_restoration` runs the actual
CLI against installed Root/Store: shared bytes survive deletion, successful
restoration needs new authority, fresh replay of the old payload expires, and an
injected lost cancellation reply remains blocked despite observed absence.

For the installed preservation and removal cases, run `bash scripts/dev/test-store.sh preservation` and `bash scripts/dev/test-store.sh removal` with prepared PocketIC.

## Whole-fleet artifacts

Inspect locally retained versions for an existing configured fleet:

```sh
canic fleet artifact list --app starter
canic fleet artifact list --app starter --details
canic fleet artifact list --app starter --json
```

The listing groups releases by Store and uses the same plan and signed-receipt
checks as publication status. It includes bootstrap publications once their exact
Root/Store identities and publication plans are retained, plus independent
publication plans. **Published** means a validated completion observation is in
this journal; **unconfirmed** means it is absent, not proof that nothing happened
remotely. `--details` exposes exact Wasm hashes, original Root/Store code bindings
and the outer **Operation** usable with `fleet status`. A different nested
publication approval identifies the narrower bootstrap step; use the outer
operation for status/apply/reconcile. JSON retains both identities and the same
structured evidence independently of `--details`.
Versions sort lexically without selecting a latest release. This is not a live
Store catalog or deployment listing. No signer or network request is used.
Keep `--config`, `--fleet` and any `--state-dir` override when selecting a journal.
Bad records are reported alongside valid rows and exit 1; they are never treated
as empty or complete. Missing journals remain absent.

For a fresh fleet, [bootstrap](root.md#deploy-the-generated-application) binds the infrastructure hashes and publishes the permanent children’s releases before installation. Each label includes the complete artifact hash. A later change to a child in a completed pool-free fleet may need two approvals: first publication of the new bytes, then upgrade of the existing child. Review the operation returned at each step. [Child upgrade commands](root.md#upgrade-the-existing-child)

## Standalone artifact inspection

From this checkout, after `make canic` and Wasm toolchain preparation:

```sh
canic artifact build --package ic-wasm-store --output target/wasm_store.wasm
canic artifact inspect target/wasm_store.wasm
```

This builds and inspects the locked Store without installing it. For simulator coverage, prepare PocketIC with `make qualification-setup`, then run `make store-test`.

## Replace the fleet Store

Use a completed fleet with no unfinished child or publication work. Change only the reviewed Store artifact. Keep the replacement bytes with Host so recovery remains possible while Store is unavailable. The supported replacement fits one 1 MiB management-cache chunk.

Root closes admission for the approved attempt, scans the closed catalog, then issues stop once. It verifies stopped status, old code and sole control before installing the exact successor. After restart, admission stays closed until Root finishes the second scan and explicitly activates that same verified attempt. The scans compare ordered release metadata, aliases, pins, incomplete uploads and quota counters. The installed preservation test separately compares stable bytes. [Maintenance authority and recovery boundaries](../design/canic-system-design.md#per-fleet-versioned-wasm-store)

Use `canic fleet status --details` for public Root observations or `canic fleet status OPERATION` for the retained journal. A public report alone cannot advance maintenance. Before a subsequent Root upgrade, Host checks the paged custody evidence for all child deliveries and Store attempts.

For a completed local fleet created on this Root generation, change the Store
Wasm input to the reviewed replacement. Run these commands from the app directory
with an identity that controls Root.

```sh
canic fleet plan --fleet local --identity canic-local
canic fleet status OPERATION --fleet local
canic fleet apply OPERATION --fleet local --identity canic-local
canic fleet reconcile OPERATION --fleet local --identity canic-local
```

Use the returned operation digest. Planning binds both canister identities, their
code, replacement bytes and original operator/deadline; it does not dispatch effects.
Apply closes, scans, stops, installs, restarts, verifies and explicitly activates
through Root. Each invocation has at most 32 continuations. Pending output suggests
reconcile for issued effects and verification, or explicit apply for new effects
within the original dispatch window. Reconcile can settle issued effects and verification, but
leaves a stopped or verified Store waiting for explicit apply. `status` reads only
retained local evidence. Interrupted attempts keep their signatures and deadlines.
Terminal status groups retained requests by evidence state so catalog scans do
not fill the display with repeated rows. Unknown and rejected attempts remain
visible; `--json` retains every individual attempt. Counts are not completion proof.
Before/after catalog counts describe retained metadata scans, not payload integrity.
Expired dispatch authority or a retained failure in a fresh-effect phase points
to status review; it does not authorize a new plan or replacement attempt.

The planner refuses concurrent artifact changes and unfinished child/publication
work. Authenticated Ready evidence advances the retained Store hash, enabling later
Root maintenance and child publication/upgrades. A completion pointer without its
signed observation cannot do so. Only a completed predecessor permits the next
sequence and code transition. The current scope is at most 1 MiB of replacement Wasm and 4096 observations per attempt. No reset,
cancellation, history eviction or mainnet maintenance is qualified. Exhaustion or an
unrecoverable effect remains blocked with its original evidence.

## Bootstrap Store for an existing Root

To create a Store, use the existing named `fleet plan` workflow. The selected
fleet must have a bound top-level `root` and an unbound `wasm-store` child with a
Wasm input. The reviewed Root executable must mount `observe_store` and
`publish_store_artifact`. Planning retains exact Store bytes, Root identity/code,
operator, network and creation budget; it creates nothing.

For named bootstrap, select the supplied Store slot in a fleet with a bound Root and unbound Store. Substitute the reviewed Root hash and the digest printed by the plan:

```sh
canic fleet plan --app starter --fleet mainnet --canister wasm_store --root-module ROOT_SHA256 --identity canic-mainnet
canic fleet apply OPERATION --app starter --fleet mainnet --identity canic-mainnet
canic fleet status OPERATION --app starter --fleet mainnet
```

Once completion is verified, use `canic fleet canister bind store --app starter --fleet mainnet --id STORE_ID` if later named operations require the explicit binding.

Creation retains Root's certified subnet first and explicitly selects that subnet
through the cycles ledger; local creation routes through Root. A changed Root
subnet or a created Store elsewhere blocks progress. Host uses its original
direct creation/install attempts while the operator controls Store, then retains
an exact `update_settings` attempt handing sole control to Root. After handover
starts, recovery validates the original creation/install evidence without trying
to reinstall. Completion requires certified Store code/sole Root control and a
retained signed replicated readiness reply. Root code/control are checked too;
keep the operator's maintenance window exclusive during this process.

If the handover reply is lost, `canic fleet reconcile OPERATION` with the same
app/fleet and identity can establish completion from certified sole control and
fresh read authority. It never creates, installs or hands over. Apply may resume
an original live handover attempt, but cannot replace an expired uncertain one.
Unknown creation/install results remain blocked under the existing direct-effect
contract. Readiness has 32 retained attempts; unresolved expired reads and
exhaustion remain blocked. Keep the journal and signer. A receipt is historical
completion evidence, not perpetual readiness or a Store maintenance contract.

For new unbound Root/Store/app deployments, use the
[whole-fleet workflow](#whole-fleet-artifacts).

## Publish a named artifact

Host uses this route for explicit publication into an existing
Store. Prerequisites: the selected fleet has bound `root` and `wasm_store` slots, with
roles `root` and `wasm-store`; `wasm_store` and the app-defined artifact slot
`app` share that Root parent. The artifact slot has a Wasm path. Root must have
the signing operator as its sole controller; Store must have Root as its sole
controller. Both reviewed module hashes must match certified metadata. Complete
the named bootstrap above and bind its returned Store ID before publication.
After whole-fleet bootstrap, bind both returned Root and Store IDs for this
publication workflow; bindings project identity and do not grant new authority.

With those prerequisites and the repository signer prepared, substitute the
reviewed hashes and returned operation digest:

```sh
canic fleet plan --app starter --fleet mainnet --canister app --publish-version 1.0.0 --store wasm_store --root-module ROOT_SHA256 --store-module STORE_SHA256 --identity canic-mainnet
canic fleet apply OPERATION --app starter --fleet mainnet --identity canic-mainnet
canic fleet status OPERATION --app starter --fleet mainnet
canic fleet reconcile OPERATION --app starter --fleet mainnet --identity canic-mainnet
```

Planning retains exact bytes, release label, network, operator and Root/Store code
identities. Apply prepares the manifest, transfers only missing chunks and
publishes; it creates no canister and grants no installation authority. Repeated
planning of the same release reuses the original approval or refuses changed
bytes/authority. Publication uses v3 records; v1/v2 deployment digests stay fixed.
A publication receipt refers to its exact retained signed observation and never
becomes a deployment receipt or reserves an app slot. Inspect it with `fleet status`;
canister inventory excludes artifact-only operations.

Each mutation retains its dispatch deadline and original signed attempt under
the existing journal lock. Reconcile only observes the approved release; fresh
read authority cannot renew upload or publish authority. An expired uncertain
mutation can be bypassed only when exact Store evidence establishes that step.
An unfinished step still needs its original live authority. Observation history
is bounded to 32 attempts; exhaustion blocks without deleting evidence.

Publication, artifact building and inspection accept up to 8 MiB, within Store’s
bounded chunk contract. Host installs Root modules up to 8 MiB, switching from direct ingress to journaled
chunked installation above 1,900,000 bytes. Inline children retain their own custody limits. No measured deployment
speedup is claimed. Whole-fleet release selection and Root maintenance with full
Store custody use the workflows above, including repeat Store replacement.
Existing-fleet migration remains pending.

`make publication-test` qualifies the real CLI and signer against installed Root
and Store, using synthetic cycles. It creates Store through the CLI, refuses
changed Root control before creation, interrupts readiness after handover, removes
the local handover reply and reconciles without repeating creation/install or
changing Root's stable bytes. Missing retained readiness evidence invalidates a
receipt. It then interrupts signing before the first chunk,
observes without mutation, resumes the original upload, reuses bytes for a second
immutable version and rejects mismatched code and missing receipt evidence. It
then creates a child from a published release above the inline size limit, recovers
a lost admission reply, reconstructs a cleared cache during upgrade, calls the
upgraded application and proves replay creates no extra canisters.

## Pins and the installation cache

`pin` retains an exact published manifest for the authenticated caller's operation.
The identity is caller, operation digest and artifact hash; an operation can pin
several artifacts, but cannot change an existing pin's release label. `observe(Pin)`
returns replicated retention evidence. At most 32 pins per artifact are retained;
exhaustion refuses new obligations without evicting old ones. Pins do not expire
or authorize installation. Persistent pin formats and migrations are owned by the
supplier's settings and artifact codecs, not Root.

`prepare_cache` requires an exact retained pin and prepares its entire bounded
artifact. It observes the cache once, uploads only missing chunks from stable
storage, and verifies every returned hash. Its dispatch deadline is at most five
minutes from admission; caller control and deadline are checked before each
upload. There are no background retries or attached cycles. A cache hit is an
observation at that moment, not a guarantee against subsequent cache clearing.
Repeating a request observes current cache contents before repair. This does not
grant Root permission to replay an uncertain installation.

Root stages and reconciles Store-backed creation through `stage_child_creation`
and `reconcile_child_creation`. Code upgrades use `stage_child_upgrade`
and `reconcile_child_upgrade`. Both operations bind the exact lifecycle
inputs when supplied. `observe_root_custody` returns the complete maintenance
record. These contracts live in `canic-management-protocol::application`. Each new request binds the v1 Host approval, child slot and exact Store
reference into a domain-separated operation digest. Store pins are acquired before
child creation or upgrade preparation. The pin callback commits before subsequent
management work. Root retains one cache request deadline and one dispatch; it
installs from Store using the approved ordered chunk list and full module hash.

A lost pin reply is reconstructed by replicated pin observation. Lost cache
completion is reconstructed from Store's actual management cache. Root maintenance
preserves both the existing journals and all Store references. Old complete-custody
and reconciliation methods refuse Store-backed operations rather than omit the
supplier binding. Every managed child uses a published Store release.

The installed fixtures use actual Root calls for pin acquisition, autonomous
creation and installation, serial upgrades and callback-loss recovery. Executables
larger than the old inline limit are installed with Root's own chunk cache empty.
Other cases cover unpublished releases, expired authority, mismatched Store custody
and replay of retained approvals. The separate Store fixture clears its cache and
rebuilds it after Store maintenance.

The first Root path deliberately remains blocked if an uncertain cache preparation
has missing chunks at reconciliation. It does not renew the original deadline or
reissue preparation automatically. Cache loss after installation dispatch never
authorizes install replay. An operator-approved cache-repair flow, existing-fleet
conversion remain pending. Root-driven Store
maintenance and fleet CLI integration are qualified above. The management-cache
listing has a bounded 64 KiB reply decoder; an oversized
listing blocks preparation/recovery rather than allocating without a bound.

Inspect a retained child creation, child upgrade or whole-fleet operation locally:

```sh
canic fleet status OPERATION --app starter --fleet local
canic fleet status OPERATION --app starter --fleet local --json
```

Status shows the pin state and original cache preparation deadline from retained
authenticated Root observations. Partial recovery replies update child progress
without erasing earlier delivery evidence. A later full observation cannot move
a pin backwards, remove a retained deadline or replace it with a different one;
conflicting journals refuse status and further operation processing. Admission-only
replies contain no delivery evidence and display unknown until it is observed,
even when a release is approved.
Child JSON includes `delivery` (or `null` until observed). The effect table reports cache preparation. Neither a
retained pin nor a past preparation establishes current cache contents. Status
does not call Root or Store, sign requests or grant a new repair allowance.

The current bounded contract accepts raw artifacts up to 8 MiB in 1 MiB chunks.
The default quota reserves 128 MiB of distinct artifact payloads and 1,024 release
labels, including incomplete uploads. Controller changes may raise those quotas
to 256 MiB and 4,096 labels. Chunk sharing does not reduce the conservative
artifact reservation. Physical backing has a separate 1 GiB limit, including
collection overhead; those admission quotas are not a promise of usable physical
capacity. Exhausted backing traps and rolls back the message. Increasing the
artifact or backing ceiling requires another qualified executable, not a silent
limit bypass. Stable records and independent collections grow incrementally;
Root has no copy of this catalog or its payloads.

## Deploy a published release

Use the completed publication operation from this fleet's retained journal.
Select the application’s direct child slot under its bound Root with `--canister`.
For a new installation, the slot must be unbound. Other application children
can share that Root. For an upgrade, Host identifies the slot from the child’s
retained creation receipt. Keep the
app's configured Wasm input identical to the selected publication. Planning checks
its completed signed publication evidence, app/fleet/network/operator and both
owner identities, then freezes the exact manifest and Store code in the child
approval. It never resolves a moving latest version. There is no payload upload
from Host to Root during admission.

From the app's config directory, with Root and Store bound and the release already
published, replace the operation/hash placeholders below. Apply authorizes Root's
fixed 1T creation grant from its existing cycles balance. New plans default to
dispatch when ready, with an expiry ten minutes after planning. An explicit future
`--execute-at UNIX_SECONDS` retains pre-dispatch admission and the following
ten-minute effect window. Existing Root code must support elapsed-time admission;
older Roots need an explicit future schedule or separately reviewed maintenance.
Keep Root funded. Replanning never rewrites retained deadlines.

```sh
canic fleet plan --app starter --fleet mainnet --canister app --release PUBLICATION_OPERATION --root-module ROOT_SHA256 --identity canic-mainnet
canic fleet apply DEPLOYMENT_OPERATION --app starter --fleet mainnet --identity canic-mainnet
canic fleet status DEPLOYMENT_OPERATION --app starter --fleet mainnet
```

Apply again after dispatch to retain completion. If admission's reply was lost,
apply reads Root's complete Store custody and checks the selected release and
operation pin. It retains the original signed admission. Explicit `fleet reconcile`
uses the same source-bound recovery contract and cannot renew spent or expired
effect authority. Certified Store code/control and same-Root-subnet checks precede unfinished work;
completed deployment replay verifies the application receipt without requiring
Store to be available. Publication evidence is required when planning, while the
resulting deployment journal independently retains its approved source and bytes.

For an upgrade, publish a different executable under a new immutable
version, update the app's Wasm input, and use the existing target/predecessor
arguments with the new publication operation:

```sh
canic fleet plan --app starter --fleet mainnet --canister app --release NEXT_PUBLICATION_OPERATION --target APP_ID --previous-module PREVIOUS_SHA256 --root-module ROOT_SHA256 --identity canic-mainnet
canic fleet apply UPGRADE_OPERATION --app starter --fleet mainnet --identity canic-mainnet
```

Apply performs the approved upgrade. Root obtains the exact release pin and prepares the management cache. A named deployment backed by whole-fleet history can use successive approvals against the last verified predecessor. Standalone named deployments without that history retain their first-upgrade limit.
