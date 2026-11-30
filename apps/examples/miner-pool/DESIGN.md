# Miner pool

From the repository root:

```sh
canic fleet start --app miner-pool --fleet local
canic fleet status --app miner-pool --fleet local --serve --port 0
```


Open the shared fleet console to inspect the pool. In `apps/examples/miner-pool`, the selected local ICP operator can call the pool's `tick` endpoint with its native command codec. Each tick explicitly requests work. The local fleet grants four worker allocations and 4 trillion cycles in total acquisition charges. Its worker approval has no expiry, so an idle demo can resume later with its remaining allowance. Parking a worker preserves its principal. [Demo lifecycle and CLI commands](../README.md#start-a-demo)

## Mining and retries

The miner hashes its principal, the round (big-endian u64) and batch ordinal
with SHA-256. A first digest byte below 64 finds a toy block. The 25% rate is
reproducible; a short session can have any number of misses. This local example
does not perform a proof-of-work search or require an entropy service.

The hub gives each active miner up to two attempts per round. A miner returns its
lifetime attempt number and hit/miss. It retains the outcomes of both ordinals
for its latest round. An exact retry after a lost reply or upgrade recovers the
original receipt. The hub confirms the expected attempt number before counting
a find. A changed target starts another round, draining any retained batch first.
If a batch needs a new worker, its round stays bound while Root is unavailable
or the allocation is pending. When the worker becomes ready, the hub records
that original batch before it processes a later goal. A request to park every
miner can therefore finish one outstanding attempt.
The pool advances when the operator issues a tick.

The low-level `tick ROUND ATTEMPTS` call takes an attempt budget for one round.
In the example directory, run `canic fleet call --canister pool --identity IDENTITY tick 1 2` for a first round with two attempts. Installed tests use
odd budgets as well, and verify grant refusal, replay, upgrade, drain and reuse.
Run `make miner-test` to exercise these cases. This version uses fresh miner and
hub layouts and a changed toy batch reply. Start a fresh local demo.

## Pool ownership

The operator approves capacity and funding at Root. An explicit application
tick requests additional workers through Root. Shrinking the goal drains
issued batches before the pool parks workers; parking preserves the allocation
and principal for reuse in this fleet. A parked worker still consumes Root
capacity. No tick deletes a worker or transfers it elsewhere.

Legacy at `377fbce` ran the scaling policy before calling the common allocation
workflow. Its regression invalidated a registered worker when the same principal
received another allocation identity. Preserve that check when binding workers
to the pool. The application owns its production goal and block receipts.
[Creation workflow](https://github.com/dragginzgame/canic-legacy/blob/377fbce/crates/canic-core/src/workflow/placement/scaling/mod.rs)
and [allocation reuse regression](https://github.com/dragginzgame/canic-legacy/blob/377fbce/crates/canic-core/src/ops/storage/placement/scaling/tests/mod.rs).

### Worker release and standby

The pool operator can park a worker and later resume its existing batches.
Explicit release is permanent for that allocation. Release parked workers
from the end of the list, after all pending dispatch has settled. The pool
retains the exact principal, slot and generation. Its four approved lifetime
ordinals include released workers.

On a sharding Root, an exact controller refill approval creates one empty
canister and consumes one physical subnet slot. The next admitted worker
can claim it and install its approved Store release. Each mining request
includes the generation Root delivered at install. Root can confirm a release
by reading the original hub's receipt for either a directly created worker or one originally claimed from the standby pool. A confirmed release stays quarantined
and consumes capacity. A controller can issue `reset-worker` with that exact target and a deadline
within ten minutes. Repeat the same call to observe stop, issue uninstall and
verify the empty module. Retained snapshots block reset. Reset progress survives
Root upgrade. After observing the empty canister, Root checks the configured
balance floor and zero snapshot memory, starts it and checks again before
returning it to inventory. Repeating the original reset returns its receipt
even after a new installation. A new worker can claim the same principal
with a fresh generation. The installed tests exercise both origins with Root and Store. A directly created worker still consumes its original creation budget after release, reset and reuse.

The hub uses `canic::worker_pool!("miner")` for assignment and lookup. Each additional worker component
gets its own `[[apps.miner-pool.fleets.local.worker_pools]]` table. A second
pool under the same parent starts at ordinal zero with its own grant. Root
charges both pools against the same subnet limit.

The local worker grant binds a reuse floor of 500 billion cycles. A change
of even one cycle conflicts with the existing approval. Omitting
`minimum_reuse_cycles` preserves the prior worker install and leaves recycling
unapproved. Both forms deliver only the exact allocation generation to the miner.

## Keeping spare canisters ready

Root can maintain a fleet standby pool even when the worker hub’s own
creation budget is zero. In a fleet with a bound Root and an approved subnet
ceiling, add the optional table below to `canic.toml`. Select an absolute
spending deadline in Unix nanoseconds. The example timestamp is illustrative.

```toml
[apps.miner-pool.fleets.local.standby_pool]
root = "root"
min_available_spares = 2
maximum_creations = 3
expires_at_ns = 1_800_000_000_000_000_000
minimum_import_cycles = 500_000_000_000

```

Review the spending ceiling and deadline before submitting the refill policy.
Set `IDENTITY` to the controller signer name and run these commands from the configured fleet directory.

```sh
canic --json fleet plan --identity "$IDENTITY" > standby-pool-plan.json
canic fleet call --canister root --identity "$IDENTITY" configure-subnet-capacity "$(jq -c '.capacity.approval' standby-pool-plan.json)"
canic fleet call --canister root --identity "$IDENTITY" configure-standby "$(jq -c '.standby.approval' standby-pool-plan.json)"
canic fleet call --canister root --identity "$IDENTITY" observe-standby
```

The target counts ready spares once across the whole subnet fleet. Permanent
children, shared shards, dedicated instances and workers all claim from it at
install admission. A hit skips canister creation; Wasm installation and readiness
still run. `canic fleet status` reads Root’s aggregate counts without signing.
A missing Root or unavailable query leaves the ready count unknown. Root retains one charge for each automatic
creation, including an uncertain one, and stops dispatching at its creation
allowance, spending deadline or physical subnet ceiling. Manual refills have
their own approvals. A fleet can import with `maximum_creations = 0`.

Use the selected operator's ICP account to adopt existing empty, running canisters on Root's subnet. Supply one principal or a file with one principal per line. Root retains a separate reservation for each. The command verifies an operator-owned candidate before handing sole control to Root. Root checks custody, code, snapshots and balance at the start and end of the two-hour quarantine. Rerun the same command after the cutoff. A refused row leaves other candidates free to proceed.

```sh
canic fleet adopt --app miner-pool PRINCIPAL
canic fleet adopt --app miner-pool --file canisters.txt
```

For a spare held by another fleet, name its Root. The source checks the destination reservation and releases that exact spare. When the source and destination operators use different ICP accounts, select the source account with `--source-identity`.

```sh
canic fleet adopt --app miner-pool --previous-root SOURCE_ROOT --file canisters.txt
```
