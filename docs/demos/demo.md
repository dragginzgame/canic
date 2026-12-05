# Managed counter example

Start with the [counter walkthrough](../../apps/examples/counter/README.md) to build the app, start a persistent local fleet, open the console and make calls. The `local` and `coordinated` fleets run independently. The checked-in `mainnet` declaration has no bound principals. For a funded deployment, follow the [Root deployment guide](root.md#deploy-the-generated-application).

## Accepted application command boundary

The app’s native codec encodes `read` and `increment` as replicated updates and decodes their replies. Canic selects the deployed canister and sends the exact request as the chosen identity. Root controls installation. The app controls access to its state.

An increment has no application-level deduplication. If the reply is lost, reconcile the original operation. The retained signed request, ID and deadline identify that attempt. A missing or undecodable reply cannot authorize another increment. See the [recovery commands](root.md#recovery-and-cleanup).

For a script, choose a key once per intended increment and keep using the same fleet journal. From the counter app directory, with the local fleet running and the visitor identity prepared:

```sh
canic fleet call --fleet local --canister counter --identity visitor --idempotency-key job-42 increment
```

Repeating this command returns the original operation and result. If the signed reply is missing, Canic observes that attempt. A different method or different request bytes under the same key are refused. Use a new key for the next intended increment.

The predecessor’s endpoint listing bound codecs to finalized builds. Canic retains that distinction between describing an endpoint and authorizing an update. [Legacy endpoint review and revisions](https://github.com/dragginzgame/canic/blob/650c89827f2026890bd45fee92a7acae8ac81849/docs/demos/demo.md#accepted-application-command-boundary)

## Installed qualification

Run these checks from the repository root with the pinned toolchain and PocketIC prepared via `make qualification-setup`. They use synthetic cycles.

| Command | What it checks |
| --- | --- |
| `make counter-test` | The standalone counter preserves its value, maintenance authority and write fence across a compatible upgrade. A failed upgrade or invalid reopen cannot reset stored state. |
| `bash scripts/dev/test-publication.sh counter_managed::` | The fleet CLI installs and upgrades the counter through Root and Store. An initially fenced child cannot satisfy readiness. A lost increment reply is recovered without applying the increment twice. |
| `bash scripts/dev/test-root.sh snapshot::` | Root executes and looks up approved snapshot steps. The test restores populated counter bytes, exercises lost callbacks and checks fencing. Opening writes requires an explicitly authorized step. |

## Application-owned local sign-in

A persistent fleet can select `issuer = "local_fixture"` in its receiver policy. Its `local_fixture.program` reads one JSON request on stdin and returns one JSON object on stdout. For this policy Canic invokes the program **before** planning receiver installs. If the process fails, Canic saves its bounded stderr in an operator-only diagnostic file and prints its path. The reservation request identifies the bound local network, controller principal, selected ICP identity name, signer executable, fleet state directory and fixture settings.

| Phase | Application responsibility |
| --- | --- |
| `reserve_issuer` | Retain the signed creation attempt before dispatch and return `{"issuer":"<canister principal>"}`. |
| `recover_issuer` | Recover that same reservation after interruption. An unresolved attempt stays blocked. |
| `verify_issuer` | Read the existing receipt and return its original principal. |
| `initialize` | After managed installation, use the installed service IDs and resolved issuer to initialize or verify application sign-in. Only put browser-public information in the reply. |

Canic retains the network and operator before invoking the reservation, checks the issuer’s certified sole controller on every start, and rejects a change of principal. Toko owns its external Internet Identity setup and the signed reservation journal. Root controls the managed services.

The fleet’s `service_install_args` table maps direct permanent application slots to installation input files relative to `canic.toml`. An Auth receiver that also appears in `attestation_receivers` takes its nonzero 16-byte DB installation nonce from this file. Startup retains those bytes and the issuer policy with the initial approval, then binds the Root principal and role key from that deployment.

For a local fleet with pools, startup installs the direct services and publishes the declared dynamic releases to the fleet Store. It sends route setup to each owning hub and creation approvals to Root. The registry singleton shares its registry’s expiry. Fresh persistent local fleets use a seven-day placement window for shards and registries unless the declaration supplies absolute deadlines. Worker pools require an absolute deadline unless a persistent local worker pool declares `local_no_expiry = true`. Both forms retain the worker count and lifetime creation budget. Relative windows begin at placement review and must exceed five minutes. Restart reuses the retained approvals. After expiry, the fleet can start and `canic fleet status` lists affected pools. The connection file lists the installed canisters. Its `placement_approvals` entries identify each component, target slot, method and retained operation ID. Shards, projects and other dynamic children acquire a principal when their parent requests one.
