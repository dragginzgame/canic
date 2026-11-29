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

From the repository root, prepare the tools and simulator once. Select the local ICP CLI account that will operate your demos.

```sh
make install-tools
make qualification-setup
.tools/ic/bin/icp identity default NAME
make demo DEMO_APP=counter
```

Choose `asset-library`, `counter`, `metrics`, `miner-pool`, `notebook`, or `user-directory`. The default is `counter`. Project Board has a design document only.

Open the printed **Fleet console** URL in your browser. Select a canister to inspect its endpoint names and call modes. The console uses an anonymous browser identity. Request forms require a matching Wire inventory. For an operator-only endpoint, use the CLI with the approved identity.

Each demo prepares its own catalog under `target/demos/APP`, then runs `canic fleet start` and `canic fleet show --serve --port 0`. The OS selects a free viewer port, so several demos can run together. Ctrl-C closes the viewer. To manage the fleet from another terminal, use the directory printed on startup:

```sh
cd target/demos/counter
canic fleet list
canic fleet call --canister counter --identity anonymous increment
canic fleet show --open --port 0
# After closing the viewer:
canic fleet stop
canic fleet start
```

Restart reuses the simulator, installed principals and journal. Miner Pool and User Directory retain the original seven-day placement approvals and the limits from their source declarations. Expiry requires explicit operator attention. The Asset Library assigns the selected operator one catalog user and the manager role. The installed two-user qualification exercises ownership using two separate signers.

To inspect source declarations and build the local Wasms without starting a simulator, enter any runnable example directory:

```sh
canic app canister list
canic app build
```
