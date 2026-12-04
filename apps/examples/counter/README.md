# Persistent counter

Root deploys a counter from a separate versioned Wasm Store. The counter owns
its stored value and its fence. The checked-in mainnet declaration has no
bound identities. The prepared local demo keeps its simulator state across restarts.

The [canister](src/lib.rs) is a Wasm library. The IC calls its [install, upgrade and update entrypoints](src/endpoints.rs) directly. The [command codec](client/main.rs) runs on
your computer when you use `canic fleet call` to read or increment the counter.

From this directory with the Canic CLI installed:

```sh
canic app canister list
canic fleet show --fleet local
canic app build
canic artifact inspect artifacts/counter.wasm
```

From the repository root, start the persistent local fleet and serve its console.

```sh
canic fleet start --app counter --fleet local
canic fleet status --app counter --fleet local --serve --port 0
```

Open the printed **Fleet console** link ending in `/console`. From a second terminal at the repository root:

```sh
canic fleet call --app counter --fleet local --canister counter --identity anonymous increment
canic fleet call --app counter --fleet local --canister counter --identity anonymous read
```

If you have an older local counter journal that the CLI cannot read, create a fresh named fleet from the same app definitions:

```sh
canic fleet init practice --app counter --network local
canic fleet start --app counter --fleet practice
canic fleet status --app counter --fleet practice --serve --port 0
```

Use `--fleet practice` for calls to that fleet.

Both calls return the same stored value. A compatible upgrade preserves it.
[Installed upgrade and snapshot checks](../../../docs/demos/demo.md#installed-qualification)

## Compare fleets with and without a Coordinator

The `local` and `coordinated` fleets use the same counter Wasm on independent
local simulators. Each has its own Root, Wasm Store and counter. The empty
`[apps.counter.fleets.coordinated.coordinator]` table adds one operator-controlled
Coordinator with a default creation budget of 1T cycles. It records which Root
is enrolled for each subnet. Root still installs the counter. A single-subnet
fleet can opt in, and declaring multiple placement subnets requires a Coordinator.

From the repository root with a selected local ICP identity, build the artifacts,
start both fleets and inspect their inventories:

```sh
canic app build --app counter
canic fleet start --app counter --fleet local
canic fleet start --app counter --fleet coordinated
canic fleet status --app counter --fleet local
canic fleet status --app counter --fleet coordinated
```

Stop either simulator independently with `canic fleet stop --app counter --fleet FLEET`.
Starting it again reuses its installation.

## Snapshot readers

By default, only Root can read the managed counter’s native snapshots. To grant
additional readers access to all of its retained snapshots, add this table to
`canic.toml` and put their principal IDs in the list.

```toml
[apps.counter.fleets.local.snapshots]
types = ["counter"]
download_principals = []
```

With the local network and installed canister IDs bound, preview the target and
reader list. Then apply the reviewed list as a Root controller. Applying an empty
list revokes the additional readers.

```sh
approval=$(canic --json fleet canister plan-snapshot-readers counter --fleet local)
echo "$approval"
canic fleet call --fleet local --canister root --identity operator configure-snapshot-readers "$approval"
```
