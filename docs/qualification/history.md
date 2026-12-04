# Scoped endpoint Wasm measurements

## Marginal Wasm size of scoped endpoints — 2026-12-03

[Canic #199](https://github.com/dragginzgame/canic/issues/199) compared Canic 0.301.0 at `8bfc0c2` with equivalent hand-written Platform entrypoints. The fixture links the stable Auth witness, including its receiver lifecycle and session mount. Every added method accepts a key and a bounded list of labels, returns the key and label count, requires the same `read` scope, and uses the default directional budgets. Each has its own export, frame ID and inspection record. Updates also record per-name metrics.

The opt-in [measurement driver](../../scripts/dev/measure-endpoint-size.py) used the measured revision’s qualification lockfile (Wire 0.34.6, Platform Runtime 0.23.31), Rust 1.100.0, `wasm32-unknown-unknown`, release `opt-level=z`, fat LTO, one codegen unit, symbol stripping, and one Binaryen 133 `wasm-opt -Oz --all-features` pass. It checks the final export names and compares the probe inspection records across builds. The counts below include the common Auth canister. Each pair is **total uncompressed module bytes / code-section payload bytes**. Metadata includes section names and headers for the probes only.

| Scoped endpoints | Canic attribute | Direct Platform | Direct Platform with shared frame helpers | Probe metadata bytes |
|---|---:|---:|---:|---:|
| 1 query | 490,903 / 457,348 | 490,903 / 457,348 | 490,980 / 457,425 | 65 |
| 2 queries | 491,101 / 457,414 | 491,101 / 457,414 | 491,102 / 457,415 | 130 |
| 8 queries | 492,027 / 457,572 | 492,027 / 457,572 | 492,028 / 457,573 | 520 |
| 1 update | 491,171 / 457,587 | 491,171 / 457,587 | 491,268 / 457,684 | 66 |
| 2 updates | 491,424 / 457,683 | 491,424 / 457,683 | 491,437 / 457,696 | 132 |
| 8 updates | 492,807 / 458,128 | 492,807 / 458,128 | 492,820 / 458,141 | 528 |

The attribute calls `require_authorization("read")` inside the admitted handler, frames the shared request and reply types with each method’s ID, emits its metadata, and delegates dispatch to Platform. Queries are synchronous. For a synchronous update Canic brackets the handler with performance counters and Platform runs it under its update task. The hand-written controls perform those same operations. Query binaries matched byte-for-byte. Update binaries matched in both measured sizes, with small byte differences inside the code section.

Adding the second query cost 198 module bytes (66 code). Adding the second update cost 253 (96 code). From one to eight, each additional query averaged 161 module bytes (32 code) and each additional update averaged 234 (77 code). Forcing all endpoints to call the same out-of-line request decoder and reply encoder added one byte at eight queries and 13 bytes at eight updates. Keep the current expansion on this evidence. These measurements isolate repeated synchronous methods with shared DTOs. Toko’s 46 removed exports also include distinct application handlers and codecs, whose share would require a matched Toko build.
