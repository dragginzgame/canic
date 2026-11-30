# Canic tools changelog

## [0.288.1] - 2026-11-30

### 🛠️ Operator tools

Host and the CLI, including the fleet console, can ship together on their own release schedule. Updating the local CLI leaves installed fleet canisters running their existing code.

Quiet ICP signing now uses the IC Host Process foreground runner. Prompts appear before a newline, and signer output stays separate from CLI JSON. [IC Tooling #21, foreground signer output](https://github.com/dragginzgame/ic-tooling/issues/21)

Inspect the local groups and the installed CLI version with these commands.

```sh
make deps-list
canic --version
```
