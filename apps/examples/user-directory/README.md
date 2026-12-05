# User directory

The shared `schema` crate builds both databases. Its model binds `Route` to the
hub's `Routes` store and `User` to the shard's `Accounts` store. Each actor passes
its canister schema type to `mount_db!`. Keep the declared store key when upgrading a
populated canister. IC DB routes each typed query to its declared store.
The separate receiver lifecycle retains the installed topology. For a shard,
`parent_storage_key` names the stable cell holding the parent principal selected
by the fleet’s approved install.

A user signs in to the hub and calls `register`. The hub selects a shard locally, asks Root for a new child when all its shards are full,
records the route, and asks the shard to insert the private
user ID. A retry returns to the same reservation. The account key comes from
the verified session’s issuer and subject. The application chooses the user ID.

| Canister | What it owns |
| --- | --- |
| [User hub](hub/src/lib.rs) | The account directory. `my_shard` returns the caller’s confirmed route. |
| [User shard](shard/src/lib.rs) | Private account rows. Only its installed parent can provision a row. `my_id` requires a session on this shard. |
| Root | Child creation, creation budgets and separate Auth grants for the hub and each shard. |
| Wasm Store | The published shard executable used when the pool grows. |

The [local fleet](canic.toml) declares the shard release and creation budget. With fresh Hub limits, the 101st distinct account receives `PoolFull`. Root controls the managed hub and shards. The hub is the shards’ application parent.

From the repository root:

```sh
canic fleet start --app user-directory --fleet local
canic fleet status --app user-directory --fleet local --serve --port 0
```

Open the shared fleet console and select `hub`. A shard is allocated on demand when a verified account registers. The protected signup walkthrough below uses fixture credentials. [Demo lifecycle and CLI commands](../README.md#start-a-demo)

From this source directory:

```sh
canic app canister list
canic app build
```

A fresh Hub allows one shard and 100 user reservations per shard. The Hub stores both limits. The client displays the supported ceilings alongside the current policy so the operator can review both before signing a raise. The ceilings are 10 shards and 200,000 reservations per shard. From a running fleet, inspect them or approve additional capacity with the operator identity.

```sh
canic fleet call --canister hub --identity operator observe-shard-pool shard
canic fleet call --canister hub --identity operator raise-shard-count shard 2
canic fleet call --canister hub --identity operator raise-shard-seats shard 150
```

Once a shard exists, use the hub client and the approved operator identity to inspect it
before draining it. Repeat drain after the application moves its last account so Root
receives the exact generation release.

```sh
canic fleet call --canister hub --identity operator observe-shard "$SHARD"
canic fleet call --canister hub --identity operator close-shard-admissions "$SHARD" "$SLOT" "$GENERATION"
canic fleet call --canister hub --identity operator drain-shard "$SHARD" "$SLOT" "$GENERATION"
```

From the repository root, run the installed example with synthetic cycles:

```sh
make qualification-setup
bash scripts/dev/test-store.sh user-directory
```

The exercise binds a disposable simulator, publishes the shard to Store, and
supplies Root with a time-limited pool approval. It signs local credentials
with a fixture key. After hub registration it separately enrolls each new
receiver and establishes a shard session before reading the private ID.
The checked-in 16-byte installation nonce and issuer are local fixture inputs.
