# Changelog

- [Runtime releases](releases/runtime/CHANGELOG.md)
- [CLI and Host releases](releases/tools/CHANGELOG.md)
- [Combined release history through 0.288.0](releases/history.md)

### Tools 0.292.0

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

### Runtime 0.292.1

Both workspaces use IC Wire 0.34.3. DB-backed examples and qualification fixtures use IC DB and schema macros 0.49.0.

### Runtime 0.292.0

The DB-backed examples and qualification fixtures now use IC DB 0.47.0 and matching schema macros.

An application can compose stable browser credential issuance with its own
endpoints and receiver sessions using `canic/auth-issuer`. The app supplies
account permission and signing authority. See the [issuer integration](docs/demos/auth.md#mounting-issuance-on-an-application).

The issuer can retain a canister-scoped threshold Ed25519 key reference.
Signing completion rechecks application permission against the original ticket.
The standard installed Auth suite now checks the fee cap, key rotation and recovery after upgrade using Platform Runtime 0.23.30 and Protocol 0.3.12.

With the repository toolchain and prepared local simulator, check the adapter
and run the installed Auth cases.

```sh
cargo check -p canic --features auth-issuer
make auth-test
```

### Tools 0.291.0

A fleet receiver policy can name a permanent issuer with `issuer = { service = "user_hub" }`.
Root reserves that service’s principal before installing receivers. In a configured
local app, start the fleet and inspect the verified canisters.

```sh
canic fleet start --app toko
canic fleet status --app toko
```

### Runtime 0.291.0 and tools 0.290.0

In `canic.toml`, use `type` for a canister declaration and `types` for the lists in `receiver_policy` and `snapshots`. Keep the credential `role` in Auth policy and grants. Rename the fleet’s `role_receivers` list to `attestation_receivers`.

In an existing app, add a shared definition and inspect its type. These commands edit and read local declarations.

```sh
canic app canister add archive --app demo --type ledger
canic app canister list --app demo
```

### ▶️ Try it

With tools 0.289.0 and a fresh runtime 0.290.0 Root, adopt existing standby canisters from a file containing one principal per line.

```sh
canic fleet adopt --app toko --file canisters.txt
```
