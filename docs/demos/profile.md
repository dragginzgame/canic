# Retired profile qualification fixture

The maintainer retired the profile application as a hands-on demo in favour of
[a persistent counter in the ongoing demo](demo.md). The profile protocol,
worker, discovery entry, manager and native test client now live under
`qualification/canic-profile-*`, with private versions independent of Canic releases.
There is no `make profile` product command.

These fixtures remain because the installed Auth/Blob composition, ownership,
capacity, failed-upgrade rollback, discovery and management tests still use them.
Moving them does not establish replacement counter coverage. Retire a fixture
only when its relevant failure cases have another qualified owner.

## Regression commands

From the repository root, after explicit simulator preparation:

```sh
make profile-test
make profile-clippy
make profile-doc
```

The profile suite builds the private worker, entry and client from the qualification workspace. See the [Storage qualification](../../qualification/README.md#storage-080-adoption) for current reopen coverage and predecessor restrictions.

## Historical profile fleet

The [retired fleet declaration](../../qualification/fixtures/profile/canic.toml) retains the original bindings. The [deployment record](https://github.com/dragginzgame/canic/blob/004623bd955a18d4bcb8ac2f79aa5a514162b12b/docs/qualification/history.md#profile-mainnet-deployment-and-preservation) gives the observed mainnet results.

## Store-backed profile fleet

The existing `profile_store` case in `make root-test` retains the Root/Store/profile
consumer proof. Its script now builds the profile components from the qualification
workspace. The current product workflow is the [Root journey](root.md); the
profile fixture does not define the new demo's application or recovery contract.
