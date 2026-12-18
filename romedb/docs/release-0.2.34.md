# RomeDB / RomeQL 0.2.34

Released for Linux x64 on 2026-12-18. [Download the release](https://github.com/romedb/romedb/releases/tag/romedb-v0.2.34).

RomeDB 0.2.34 is a maintenance release: it updates one dependency, and its source now also builds for Windows x64. The packages are for Linux x64 only, as before. The engine, RomeQL, `romedb serve`'s API and the storage format are the same as in 0.2.33.

- **`serde_json` moves from 1.0.140 to 1.0.157.** RustSec published three advisories for `serde_json` on 2026-12-06: RUSTSEC-2026-0649, RUSTSEC-2026-0650 and RUSTSEC-2026-0659. Two of them need the `raw_value` feature of `serde_json`, which no RomeDB package turns on, and the third needs a map with a `bool` key, which the RomeDB source does not have. So 0.2.33 and earlier releases are not known to be exposed. This release makes the update so that no shipped package has a version with a known advisory. `serde_json` 1.0.157 brings one new package, `zmij` 1.0.23.
- **Large floats print with a plus sign in the exponent.** `serde_json` 1.0.157 writes a float of 1e16 or more as `1e+21`, where 1.0.140 wrote `1e21`. This shows in the JSON output of the CLI and of `romedb serve`, and in the text of stored documents. The value is the same and every JSON reader accepts both forms. 0.2.33 and 0.2.34 read each other's files: on one file written by both, unique indexes, lookups and `DISTINCT` give the same results in both versions. Only a program that compares the JSON text itself can see the change.
- **The source builds for Windows x64.** The engine, the CLI, `romedb serve`, the Node package and the C and Python libraries build for `x86_64-pc-windows-gnullvm`, and their tests pass on Windows 11. There is no Windows package in this release, and Windows is not a qualified target. [Building RomeDB for Windows x64](windows-build.md) records the results, the differences from Linux and what a Windows release still needs.
- **No change on Linux from the Windows work.** The operating-system calls of `romedb serve` (file modes, the folder lock, the token file check) moved into one module and make the same calls as before. `crunchy` moves from 0.2.3 to 0.2.4, which builds for Windows on Linux.

Upgrading. 0.2.34 opens databases from 0.2.13 to 0.2.33 with no change, and adds no storage format change, so 0.2.33 can open its files. Keep `@romedb/node` and `@romedb/client` at the same version.

Security. The shipping dependency review finds no vulnerabilities. It accepts one informational notice, RUSTSEC-2026-0543: `chrono` is unmaintained. The Turso engine uses it, it has no fixed version, and 0.2.33 ships the same version. See [the review](dependency-security.md) and [qualification](release-0.2.34-qualification.json).

The build source is `ca3e24e4d9a976c1f0be9a0cb503ca49f32df346`. [Exact-source CI](https://github.com/romedb/romedb/actions/runs/50269754021) passes. All 64 installed verification groups pass on Node 22.0.0 and 24.19.0, CPython 3.10.21, 3.12.3 and 3.14.7, PHP FFI, Go, Swift and .NET, including the upgrades from the 0.2.13 to 0.2.33 packages. The production-profile Rust consumer and the bounded application workload also pass.

The bench figures in the archive are from a second run on a quiet machine: 155.7 and 156.7 operations a second, where 0.2.33 measured 155.2 and 153.3 in the same session. The bench inside the release run measured 81.0 and 133.1 while other work used the machine.
