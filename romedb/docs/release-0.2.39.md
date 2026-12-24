# RomeDB / RomeQL 0.2.39

Released for Linux x64 on 2026-12-24. [Download the release](https://github.com/romedb/romedb/releases/tag/romedb-v0.2.39).

RomeDB 0.2.39 lets writes to the same row wait for each other in `romedb serve`, instead of refusing one of them. The storage format and the catalog version are the same as in 0.2.38.

- **A write waits for the write that holds its row.** When two requests to `romedb serve` changed the same row at the same time, one failed at once with `RDB_WRITE_CONFLICT`. It now waits up to 5 seconds for the other and then runs on its result. In our test, 12 clients sent 600 writes to three rows. 0.2.38 refused 276 to 322 of them, and 0.2.39 stored all 600 in about the same time.
- **Seeking in a stored video works.** A signed file URL of `romedb serve` answers one byte range and `HEAD`, so a player can start in the middle of a file.

What can look different.

- A write that waits keeps its place among the running requests.
- After 5 seconds the write still fails with `RDB_WRITE_CONFLICT`, as before. The error says that nothing was stored, so you can send it again.
- `openEmbedded` and RomeDB Cloud do not change.

Known limits.

- A statement that is cancelled can run up to 32 more instructions.
- One query can follow 16,384 different links and 64 MiB of linked documents. For a filter over many linked records, a `JOIN` reads less.

Upgrading. 0.2.39 opens databases from 0.2.13 to 0.2.38 with no change, and adds no storage format change, so 0.2.38 can open its files. Keep `@romedb/node` and `@romedb/client` at the same version.

Security. The shipping dependency review finds no vulnerabilities. It accepts one informational notice, RUSTSEC-2026-0543: `chrono` is unmaintained. The Turso engine uses it, it has no fixed version, and 0.2.38 ships the same version. See [the review](dependency-security.md) and [qualification](release-0.2.39-qualification.json).

The build source is `239b7af821e87f5c39d6f1c545a85c6c16352532`. [Exact-source CI](https://github.com/romedb/romedb/actions/runs/51601374185) passes. All 74 installed verification groups pass on Node 22.0.0 and 24.19.0, CPython 3.10.21, 3.12.3 and 3.14.7, PHP FFI, Go, Swift and .NET, including the upgrades from the 0.2.13 to 0.2.38 packages. The production-profile Rust consumer and the bounded application workload also pass.
