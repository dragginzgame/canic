# Example fleets

The fleet designs below each have a distinct hands-on exercise.

| Fleet design | Status | What to try |
| --- | --- | --- |
| [Counter](counter/DESIGN.md) | Runnable, persistent upgrades | Increment a value, upgrade the executable and read the retained value. |
| [Metrics](metrics/README.md) | Runnable, IC Metrics | Inspect completed updates and handler instruction counts through the controlling Root. |
| [Notebook](notebook/DESIGN.md) | Runnable, local snapshot recovery | Restore “draft” and verify edits stay fenced until the installer reopens them. |
| [Asset library](asset-library/DESIGN.md) | Runnable, local two-user catalog | Release Alice’s reference while Bob retains a live reference to the same object. |
| [User directory](user-directory/DESIGN.md) | Runnable, revocation walkthrough planned | Register two accounts on different shards and retry the first signup. |
| [Project board](project-board/DESIGN.md) | Planned | Upgrade one project subtree and inspect the untouched sibling. |
| [Miner pool](miner-pool/DESIGN.md) | Installed local fleet | Change the active miner count, watch live finds and misses, and park or resume the same IDs. |

## Start a demo

With Canic, the simulator and a local operator account prepared, run these commands at the repository root:

```sh
canic fleet start --app counter --fleet local
canic fleet status --app counter --fleet local --serve --port 0
```

Click **Fleet console** (the URL ending in `/console`) and select a canister. The **NETWORK** address opens the IC simulator dashboard. The viewer chooses a free port. Ctrl-C closes the viewer and leaves the fleet running.

From another terminal at the repository root:

```sh
canic fleet list --app counter
canic fleet call --app counter --fleet local --canister counter --identity anonymous increment
canic fleet call --app counter --fleet local --canister counter --identity anonymous read
canic fleet stop --app counter --fleet local
```

Repeat the start command to resume. For any other runnable example, replace `counter` in the start and status commands with `asset-library`, `metrics`, `miner-pool`, `notebook` or `user-directory`. Project Board is a design only.

Restart reuses the simulator, installed principals and journal. Miner Pool authorizes up to four worker allocations and 4 trillion cycles in total acquisition charges, with no expiry. User Directory keeps its original seven-day shard approval across restarts. The Asset Library assigns the selected operator one catalog user and the manager role. The installed two-user qualification exercises ownership using two separate signers.

To inspect source declarations and build the local Wasms without starting a simulator, enter any runnable example directory:

```sh
canic app canister list
canic app build
```
