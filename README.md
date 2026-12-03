# Canic

Canic builds Internet Computer applications and manages their fleets. An app declares its canisters, build recipes and parent relationships in `canic.toml`. Each fleet binds that app to a network and keeps its own deployment journal. For a managed fleet, Root controls installations and the versioned Wasm Store holds the approved releases.

## Start here

- **Run a fleet.** Start the counter, open its fleet console and stop or resume the local simulator. [Local walkthrough](#install-and-try-the-local-fleet)
- **Build an app.** Declare canister types and build inputs once, then select a fleet for deployment. [App and fleet setup](#initialize-an-app-and-fleet)
- **Understand the design.** Follow the current operator contract and qualification evidence, or explore planned capabilities. [System design](docs/design/canic-system-design.md)

## Install and try the local fleet

From this checkout, with Rustup and the repository's pinned Rust toolchain installed:

```sh
rustup target add wasm32-unknown-unknown --toolchain 1.100.0
make install-tools
make qualification-setup
make canic
canic --help
.tools/ic/bin/icp identity default NAME
```

With those prerequisites installed, start the counter from the repository root and serve its console:

```sh
canic fleet start --app counter --fleet local
canic fleet status --app counter --fleet local --serve --port 0
```

Replace `NAME` with your local operator account during setup. Open the printed **Fleet console** URL ending in `/console` to inspect Root, Store and counter. The **NETWORK** URL is the IC simulator. Ctrl-C closes the viewer. To checkpoint and stop the fleet, run `canic fleet stop --app counter --fleet local`. Repeat the start command to resume it. All six runnable examples use the same console. [Example fleets and commands](apps/examples/README.md)

## Prepare local development assets during startup

Any app can declare the files its local fleets need. For example, if the app’s frontend build produces `dist/signup.js`, add this to its existing `canic.toml`:

```toml
[[apps.demo.local_prepare.artifacts]]
outputs = ["dist/signup.js"]
command = ["npm", "run", "build"]
```

During `canic fleet start`, Canic checks the recipes in order. It runs a build when an output is missing or empty, or its previous build was interrupted. Commands run directly from the app directory with the local operator’s permissions. An optional `verify` argument array checks both existing and newly built files. A failed check stops startup and identifies the output. Listing apps or fleets never runs builds. If installation bytes depend on the selected local ICP account, the recipe can set `pass_local_operator = true`. Canic appends the public principal to the build and verification argument lists. Asset Library and Miner Pool use this to check that their retained installation inputs still match the selected operator.

A fixture that generates one persistent local fleet can also set `catalog = "inputs/catalog.toml"` under `[apps.demo.local_prepare]` and declare that file as a dedicated recipe output. Both declarations must agree on app, fleet, network and frontend. Paths in the catalog resolve from the checked-in declaration. Keep the original catalog and approved install inputs for restart and recovery.

## Initialize an app and fleet

From the Canic checkout, generate a new application in an unused directory and build it:

```sh
canic app init hello --source hello
cd hello
canic app build
```

An app can build with zero fleets. For an existing Rust workspace, use `canic app init NAME` and `canic app canister add` to declare its existing packages. [Application template](apps/template/README.md)

When you're ready to plan a mainnet fleet, run these commands from the generated directory with your ICP CLI identity. Replace `my-operator` with its name.

```sh
canic fleet init mainnet --network ic
canic fleet plan --identity my-operator
```

Review the network, controller, artifacts, cycle ceilings and deadline. The plan prints the exact apply command. Running it authorizes spending from the operator's funded cycles-ledger account. If an attempt is interrupted, inspect and resume the same operation. Preserve the fleet's journal and signed attempts. [Deployment, funding and recovery](docs/demos/root.md#deploy-the-generated-application) · [Existing standalone journals](docs/demos/standalone-journal.md)

## Inspect the fleet

From the project directory:

```sh
canic fleet show
canic fleet status
canic fleet status --watch
```

`show` reads the configured tree, frontend and standby policy offline. `status` observes deployed canisters, controllers, frontend port availability and standby capacity. Add an operation digest to inspect its retained progress offline. The watcher prints a localhost URL. Use `--app` and `--fleet` when selection is ambiguous, or `--config` for a specific declaration. The repository's [hello-world config](canic.toml) and [historical profile config](qualification/fixtures/profile/canic.toml) remain available for observation.

## Command contexts

Use `canic --help` to list command groups and an action's `--help` for its arguments. For example, `canic fleet --help` lists fleet operations and `canic fleet auth --help` lists enrollment approvals. [Configuration and selection rules](docs/design/canic-system-design.md#5-configuration-and-operator-experience) · [Wire contract checks](docs/wire-ci.md)

## Check the mainnet wallet

```sh
canic wallet o5trf-oqyg7-cawjp-xs4pw-aomb3-iwki5-hyezf-qahfz-j3ffd-jh4fc-oqe
```

This reads public ICP and cycles-ledger balances for the Canic operator's default account. Add `--address-only` to derive its ICP receive address offline. Operators fund deployment cycles separately.

## Development

`make help` lists repository commands. Run the focused checks for the component you change. `make ci` runs the full local gate.

### Release groups

Choose `tools` for Host, the CLI and its embedded console, or `runtime` for the SDK, macros, management crates, the retirement module and Root. Examples follow the runtime version and stay private. The qualification workspace keeps its own package versions. A tools release leaves deployed fleets on their installed Wasm.

```sh
make deps-list
make RELEASE_GROUP=tools release-prepare VERSION=0.288.1
```

Preparation matches the pending group changelog and updates the selected manifests and both lockfiles. Commit the reviewed changes and tag the release commit as `tools-v<VERSION>` or `runtime-v<VERSION>`. Use a clean delivery checkout with the prepared simulator for publication. Each publication qualifies the CLI against the current Root from the release checkout and its committed lockfiles. When both groups are ready, prepare their versions individually and put both tags on the same commit. Select both groups in one publication to run the shared suite once and submit their versioned packages to Cargo in dependency order.

```sh
# Publish just the tools.
make RELEASE_GROUP=tools publish

# Or publish both tagged groups together.
make RELEASE_GROUP="runtime tools" publish
```

Use `publish-check` in place of `publish` for a dry run. Each invocation runs qualification. If a combined upload is interrupted, use its retained publication intent and check each exact version on crates.io before selecting any remaining packages with `PACKAGE`.

On Linux x86-64, a tools-only change confined to the Store or management status renderer, its status tests, and the tools changelog runs lint, the CLI journey, and the installed publication suite. The selector compares the complete change against a full suite followed by a successful crates.io upload on the same host. It checks both lockfiles and manifests against the normal tools version transaction. A Host change, a changed dependency or tool configuration, or missing evidence runs the full suite. Keep the publication evidence directory for the next release. Dry runs, partial package uploads and narrowed runs cannot establish a baseline. [Toko Tooling #409 — publication identity for validation hooks](https://github.com/dragginzgame/toko-tooling/issues/409)

When a new command requires a newer Root contract, identify the required runtime version in that command’s diagnostic. Keep existing commands usable on the supported baseline. Release new runtime packages before tools that depend on them. A fleet owner separately approves any deployed Root upgrade.

- [Qualification guide](qualification/README.md) for test commands and the guarantees each suite exercises.
- [System design](docs/design/canic-system-design.md) for ownership, scope and recovery contracts.
- [Repository instructions](AGENTS.md) and [Toko Tooling](TOKO-TOOLING.md) for contributor and release rules.
- [Licence](LICENSE.md), [changelog](CHANGELOG.md) and [legacy Canic](https://github.com/dragginzgame/canic-legacy).

### Browse database rows with Explorer

For a canister using `canic/db-store` and IC DB 0.52.5, mount browse alongside
the application's existing `mount_db!`. Supply the attached session, a function
`authorize(caller: ic_db::Principal) -> Result<(), String>` that checks the
application's browse permission, and the fields Explorer may read. Include every
primary-key component in the visible fields. Exposing a structured field exposes
its contents.

```rust
use ic_db::{BrowseEntity, BrowseStore, Entity};

const EXPOSED: &[BrowseStore<'_>] = &[BrowseStore {
    key: "witness.catalog.v1",
    entities: &[BrowseEntity { entity: Project::SCHEMA.name, fields: &["id"] }],
}];

canic::mount_db_browse!(
    session = database::store::session,
    authorize = authorize,
    policy = EXPOSED,
);
```

The caller selects an exposed store and entity on each query. The default page
admits up to 32 rows and 4096 projected DB bytes. To lower those bounds, add
`limits = canic::db::browse::PageLimits { rows: 8, bytes: 1024 }`.
IC DB returns a truncation marker for a field that does not fit. A client
receiving a page-limit refusal can retry with a smaller page. A refused cursor
requires a fresh traversal. For a primary-key lookup, pass the components in schema
order. A compound key containing a unit enum and a timestamp takes the displayed
variant name and signed milliseconds, for example `key: ["Opened", "-42"]`.
IC DB determines which field types can be primary keys.

Run `canic app export-wire --app APP --out CLIENT_DIRECTORY` to generate the
client. In the page hosting IC DB Explorer, assign its `readPage` function
using the generated adapter. Here `catalog` is the application's canister slot
and `signedTransport(signal)` supplies the app's authenticated raw transport.

```ts
import { clients, explorerReadPage } from "./generated/index.js";

const readPage = explorerReadPage((id, signal) => clients.catalog(id, signedTransport(signal)));
window.icDbExplorer = { canisters, readPage };
```

The app supplies Explorer's canister list and compiled store schemas. The same
mount works on any network. The anonymous fleet console lists the endpoint and
directs users to the signed application for browsing.
