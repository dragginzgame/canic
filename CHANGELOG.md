# Changelog

- [Runtime releases](releases/runtime/CHANGELOG.md)
- [CLI and Host releases](releases/tools/CHANGELOG.md)
- [Combined release history through 0.288.0](releases/history.md)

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
