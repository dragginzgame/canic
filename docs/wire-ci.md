# Check an application's Wire API in CI

Run this in a checkout with the matching Canic CLI, Cargo toolchain and
`wasm32-unknown-unknown` target installed. Commit the workspace lockfile.
A newly generated starter includes its inspector and reviewed greeting baseline.

```sh
canic app check-wire
```

Use `--config path/to/canic.toml` for another config or `--app NAME` for a
multi-app config. The check builds the selected app's application canisters
from their normal recipes, then runs a separate native inspector per actor
with the same recipe features plus inspection. It compares the mounted names
and query/update modes with the compiled Wasm exports. It then compares method
IDs and the complete request and reply schema graphs with
`wire-baseline/<app>/contracts.json` beside the config. Supplied Root, Store and
retirement module packages have their own owners. No fleet, signer or simulator is needed.

After installing the CLI and toolchain, a consumer's PR workflow needs one step:

```yaml
- name: Check application Wire contracts
  run: canic app check-wire
```

## Generate the greeting client

With a matching CLI installed, run these commands from a Canic checkout. Pick an unused directory for the starter and an unused output directory for the generated files.

```sh
canic app init hello --source frontend-example --canic-source .
cd frontend-example
canic app export-wire --out generated
```

The exporter uses the same Wasm-checked inventory as `check-wire`. IC Wire generates each actor’s service factory and method codecs. Pass the target canister ID and a transport implementing `query(id, method, bytes)` and `update(id, method, bytes)`. Both return the raw reply bytes. A frontend can use its existing agent and identity.

```ts
import { clients, type Transport } from "./generated/index.js";

export async function greetVisitor<Id>(id: Id, transport: Transport<Id>, name: string) {
  const app = clients.app(id, transport);
  const [greeting] = await app.greet([name]);
  return greeting.message;
}
```

The earlier producer research for legacy revision `377fbce` in the [system design](design/canic-system-design.md#endpoint-ownership-and-actor-composition) applies here. Keep the native actor inspection and finalized Wasm comparison as the inventory source. Export is local and needs no fleet.

## Check what Rust receives and TypeScript reads

Two positional strings can trade places while still decoding successfully. Give each
field a distinct example value. Choose a different set of values for the reply so
a round trip through the same incorrect mapping cannot pass.

The export includes a Node CI helper in `conformance.mjs`. Supply a generated method call, a
function that passes its raw request frame to Rust and returns the named values Rust
decoded, and a reply frame encoded independently by Rust. Use the mounted endpoint’s
actual `Contract::decode_request` and `Contract::encode_reply` in your Rust witness.
The helper compares both results and labels a mismatch with the method and direction.

For example, save this as `check-address.mjs` beside the generated directory.
The example witness accepts raw bytes on stdin for `observe` and prints the decoded
record as JSON. For `reply` it writes the binary frame for its own fixed address.

```js
import { execFileSync } from 'node:child_process';
import { assertWireContract, loadClients } from './generated/conformance.mjs';

const clients = await loadClients();
const request = { address: { city: 'Edinburgh', street: 'George Street' } };
const witness = process.argv[2];
await assertWireContract({
  method: 'address_book',
  mode: 'update',
  invoke: transport => clients.app('test', transport).address_book([request]),
  observeRequest: bytes => JSON.parse(execFileSync(witness, ['observe'], { input: bytes })),
  expectedRequest: request,
  replyBytes: execFileSync(witness, ['reply'], { input: new Uint8Array() }),
  expectedReply: [{ address: { city: 'Bath', street: 'Queen Square' } }],
});
```

In CI, use Node.js 24.9 or newer and an unused export directory. For an application with a
Rust example named `conformance` and Cargo’s default target directory, run:

```sh
cargo build --locked --example conformance
canic app export-wire --out generated
node --experimental-transform-types check-address.mjs target/debug/examples/conformance
```

Canic’s [Rust witness and client assertions](../qualification/fixtures/wire-conformance/)
exercise the correct mapping, a request-only swap and a reply-only swap. Run
`bash scripts/dev/test-wire-conformance.sh` from the Canic checkout to reproduce
all three. This check exercises the endpoint codec without provisioning a fleet.

## Adopt it in an existing actor

In each application actor package, use a kebab-case example name ending in `-wire`. Both
`my_hub` and `my-hub` use `my-hub-wire`. Rename any older underscore-spelled example target in Cargo.toml.

```toml
[features]
inspection = ["canic/inspection"]

[[example]]
name = "my-hub-wire"
path = "examples/wire.rs"
required-features = ["inspection"]
```

Link just this actor from the example. A library with a custom Cargo lib name
uses that name in the import. Keep the actor's `rlib` alongside its `cdylib`.

```rust
use my_hub as _;

fn main() -> Result<(), String> {
    canic::inspection::print_manifest(&Default::default())
}
```

Forward the inspection feature to any application schema crates that need it.
Derive `ic_wire::WireSchema` for ordinary Serde structs and enums. Canic places the fixed body inside a sparse message. Generated TypeScript represents each application request and reply as a one-element tuple. For a custom Serde representation,
supply a separately tested layout with `Schemas::describe_as` and pass those
schemas to `print_manifest`. The inspector includes dependency-provided mounts
such as the shared metrics query. Canic classifies the exact IC Timers `update __ic_scheduling_once`
export as a runtime callback. Actors using retained Once timers need no extra
configuration. The callback stays out of the baseline and generated client.
Every other callable export must match a Wire declaration by name and mode. Lifecycle hooks are outside the callable export table.

## Review a change

A missing or changed baseline fails the command and prints the path of a
separate candidate file. On an existing app, compare it with the reviewed
file using `git diff --no-index -- BASELINE CANDIDATE`. Inspect the affected
method, direction and schema, and check representative client bytes when the
encoding changes. For an intentional change, copy the reviewed candidate to
the reported baseline path, commit it alongside the contract, and rerun the
command. For first adoption, create the baseline's parent directory first.
CI never accepts a candidate automatically. This is a contract drift check.
Authorization behavior and compatibility with deployed clients require their
own tests.


## Share an inline attested endpoint with a Rust sender

For a receiver-only declaration, write `#[canic::query(canister_types = &[PROJECT])]`
or `#[canic::update(canister_types = &[PROJECT, PROJECT_REGISTRY])]` on the handler.
The ordinary Wire limits apply to the framed request including its proof.
Use `limits` and `reply_limits` when the protocol specifies directional budgets.

When two workspace packages need the same declaration, keep the handler in
one shared Rust source file and import the attribute where the file is included.
For example, a shared `lookup.rs` can contain:

```rust
#[update(canister_types = &[PROJECT, PROJECT_REGISTRY])]
pub fn lookup(account: AuthSubject) -> Option<UserId> {
    ops::lookup(account)
}
```

In the receiver module, import `canic::update`, the protocol types and constants,
and the application's `ops` module. In the passive protocol module, import
`canic::attested_method as update` and the same protocol types and constants.
Each module uses `include!("path/to/lookup.rs");` with its path to that file.
The protocol crate selects Canic’s `endpoints` feature. The receiver
also needs `role-verification` and its installed Root pin.

The descriptor expansion emits the type `lookup` with the function's visibility,
name, method ID, types, admitted caller types and budgets. It omits the body and the IC export.
A sender enables Canic’s `role-attestation` feature and calls the named service with
`call_service::<protocol::lookup>("user_hub", 5, account, authorize).await`.
Use `call_service_by_type::<protocol::lookup>("user_hub", 5, account, authorize).await`
when exactly one published service should have that type. Missing and ambiguous types
refuse before proof renewal. Conventional hubs and shards attach the client at install
and reopen; it renews on demand and rechecks application permission after renewal.
Keep an explicit shared `RoleMethod` and `attested_method = M` when an existing
protocol uses a custom numeric ID.

## Share a guarded endpoint with a Rust caller

Miner Pool declares `mine` once in [mine.rs](../apps/examples/miner-pool/miner/src/mine.rs).
Its miner imports `canic::update` and the receiver-local `require_parent` guard.
Its hub includes the same file in a protocol module with `use canic::method_descriptor as update;`.
The generated type implements `canic::method::Contract`. The caller needs only
Canic’s `endpoints` feature and any types or budget constants referenced by the signature.

Use `call::<protocol::mine>(target, seconds, &batch).await` for a bounded wait or
`call_unbounded::<protocol::mine>(target, &batch).await` for an unbounded wait.
Both use the exported name (including a `name` override) to derive the Wire ID.
Request and reply limits follow the mounted declaration. The installed receiver
checks its guard against the actual caller on every request.

Host inspection reports each method’s effective `request_limits` and `reply_limits`, including the frame header and allocation allowance. Read them from the mounted inventory when generating client manifests. Plain `contract = M` mounts require a plain method. For a shared role method use `attested_method = M` so the receiver verifies the proof.

## Endpoint frames and stored values

Application endpoints default to a 16 KiB frame, 384 KiB of allocation accounting, 4,096 node visits and depth 16 in each direction. Set `limits` for both directions and `reply_limits` for a different reply budget. A transport `guard` runs before argument copy. On a scoped handler, `scope_guard` receives the admitted authorization and may return the application’s error before the handler body runs.

Use `canic::method::Contract` for typed request and reply framing. A client that discovers its method ID at runtime can use `canic::method::Frame` with `encode_frame` or `decode_frame`. Both paths require a method ID, a direction and the appropriate limits. Endpoint DTOs can import bounded types and `WireSchema` directly from `canic::method`. For the schema derive on a Serde DTO, use `#[wire(crate = "canic::method")]`.

Applications own their persistent formats. New internal Serde records can use Postcard directly. The notebook keeps its v1 bounded Wire payload, including the empty extension block, through its direct IC Wire dependency.

## Reading optional reply extensions in a fixture

Canic’s ordinary decoder rejects unknown extensions. A fixture that knows a reply’s positional body and treats every root extension as optional can use the public Wire projection API with the method’s response identity and limits. Visiting the extension block checks field framing, order and the shared budget while skipping the extension payloads.

```rust
use ic_wire::{self as wire, Direction, Encoding, Limits};

fn fixture_reply<'de, T: serde::Deserialize<'de>>(
    bytes: &'de [u8],
    method: u64,
    limits: Limits,
) -> Result<T, wire::Error> {
    let frame = Encoding::Frame { method, direction: Direction::Response };
    wire::evolution::decode_projected(bytes, frame, limits, |record, context| {
        record.extensions.visit(context, |_, _| Ok(()))?;
        Ok(record.core)
    })
}
```
