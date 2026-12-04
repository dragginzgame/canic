# Retained autonomous-management qualification

The profile application is retired as a hands-on demo. The selected consumer is
now the [ongoing demo](demo.md), with a persistent counter and explicit recovery.
The original profile manager/worker remain private qualification fixtures because
they exercise autonomous creation, callback loss, finite authority and state
preservation independently from the simple greeting journey.

## Local regression

After preparing the simulator explicitly, run from the repository root:

```sh
make growth-test
```

The script builds the CLI, the fleet Wasm Store and the profile fixtures. The manager admits an exact published release for each child creation and upgrade. It uses
synthetic cycles.

See the [qualification contract](../../qualification/README.md#application-owned-growth-journey)
for interruption, exact replay, expiry, reserve and maintenance assertions. Existing
custody/codec tests remain with `canic-management` and its passive protocol.

For historical fleet identities, see the [profile fixture](profile.md#historical-profile-fleet).
