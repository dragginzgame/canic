# Qualification fixtures

The Root reopen test uses gzip-compressed PocketIC stable-memory images captured after child creation reached `Ready`. It injects each image into an inert module, attempts to upgrade to the current Root, and checks the module hash and every stable byte after refusal.

| Image | Source Wasm SHA-256 | Uncompressed stable bytes | Stable image SHA-256 |
| --- | --- | ---: | --- |
| `root-one-child-history.stable.gz` (CUJ3, allocator) | `3de14eb8422bb99c57f9c63870523460fb9d7b3d4c5f0ef5f7a75cc0c1333c3a` | 1,179,648 | `b5e61eea4a903532d8c16f048ad8091dd4f8d1a557916dd8ce7e5cbdf5a8c0e8` |
| `root-greeting-records.stable.gz` (CUJ9, Storage records) | `0b51b0b4c5f980c9a40d13ac65f6d92f4d1b6b47c211727b6b59eb5ec1aeaa30` | 1,114,112 | `3f3bf6a3e6e025698fbe7eb0d9c888d70b35a1b694ed138bcc3eff00e27c322a` |

The Hub hard-cut test uses `user-shard-hub-03042.stable.gz`. The image was captured from the locked `canic-shard-hub` at `660b80e` after its operator configured the pool `user_shard` with 77 seats. The 524,288 uncompressed bytes have SHA-256 `0920322824aac761eda721f7a8e4da61cf9cea88d817017f5dd9a601317bc666`. The source Wasm has SHA-256 `2405ce8dfd8ddca8cb0777a1a10821c9165199047a86a3c428d5778c81783549`.

The remaining Wasms exercise installed behavior.

| Wasm | What requires the executable |
| --- | --- |
| `blob-catalog-01006.wasm` | Populate and drain a two-owner Blob catalog, then read the original references after upgrade refusal. |
| `blob-catalog-01150.wasm` | Read the drained reference after refusal at the Blob Postcard format boundary. |
| `root-single-upgrade.wasm` | Verify the original Root still reports its scheduled or completed child approval after rollback. |
| `root-positional-children.wasm` | Attempt an actual downgrade with pending and completed children. Verify that the current owner keeps both identities and can continue their work. |
| `root-store-quiescence.wasm` | Close or stop an installed Store, then read the original approval, phase and stop evidence after a refused upgrade. |
| `root-store-single-maintenance.wasm` | Attempt a downgrade after ten Store replacements. Verify the current Root retains every successor and can still publish and admit a child. |
| `root-release-scan.wasm` | Exercise a refused scan before and after rollback and a downgrade with an active removal cursor. |
| `store-0.7.0.wasm` | Serve the positional publication, deletion and maintenance calls used by the quiescence and release-scan Roots. |

These are the retained qualification artifacts. Their hashes identify the exact binaries used in the tests.

| Wasm | Origin | SHA-256 |
| --- | --- | --- |
| `blob-catalog-01006.wasm` | Blob 0.100.6 qualification | `ddb725f52f1c819c652d4a47b967081a221a5832c5e616eb21e34b02ae89d96d` |
| `blob-catalog-01150.wasm` | Blob 0.115.0 qualification | `e37e7ea4dae561b4516c940dca83d202a6bec1e75b6c07bb1d87fafb8d1ca318` |
| `root-single-upgrade.wasm` | pre-0.204 qualification | `e4a4127abd525f59378503dcdb98fcb13f8eb9895673d4d8a4dea41d85e24296` |
| `root-positional-children.wasm` | 0.216.4 plus pending slot cleanup | `a00ce6fcac8687c9c350e317c53d2d653665c1c531639af9d07961ade96cc90d` |
| `root-store-quiescence.wasm` | 0.209.0 qualification | `f032cb36ce3599aa5141f7d6cf4673463720a634fd81aaf193ac120db590c785` |
| `root-store-single-maintenance.wasm` | 0.215.0 qualification | `85f7081e96acb978617ac7cdac0262a4ab44d13ebda73b8fcfc7b1171d1c2573` |
| `root-release-scan.wasm` | Canic 37270cb plus Store 0.2.3 adoption | `2f099c8d8d5bd9919963900b4002cf25ca50518bd38df9463ef35a19e595d24d` |
| `store-0.7.0.wasm` | Store 0.7.0 | `1c13ca9792942756c94b0b9a80499a39dcb42f462cee6bf7084bf910b6e77a74` |
