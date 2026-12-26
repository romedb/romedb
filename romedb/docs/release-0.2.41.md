# RomeDB / RomeQL 0.2.41

Released for Linux x64 on 2026-12-26. [Download the release](https://github.com/romedb/romedb/releases/tag/romedb-v0.2.41).

RomeDB 0.2.41 builds vector indexes about three times as fast and answers graph and grouping queries sooner. `romedb serve` no longer refuses a write because other clients write at the same time. The storage format and the catalog version are the same as in 0.2.40.

- **Faster queries and index builds.** The times are medians from our benchmark, before and after the change, on one computer:

  | Test | Before | After |
  | --- | --- | --- |
  | Build a vector index | 15.7 s | 4.7 s |
  | Two-hop graph query | 5.0 ms | 3.4 ms |
  | Group documents | 384 ms | 325 ms |
  | Group rows | 71 ms | 61 ms |
  | Vector search | 7.0 ms | 6.4 ms |

  Single reads, lists and joins take the same time as before.

- **Vector indexes are built by up to eight threads.** After a build, RomeDB checks that a search can reach every vector, and adds the ones that it cannot reach again.
- **Writes beside other writes.** In `romedb serve`, a write runs again when another client publishes a change first. It could lose 16 times in a row and fail with `RDB_WRITE_CONFLICT`. Now, after four lost attempts, the others wait until it is done.
- **The first write of a connection is faster.** A transaction no longer creates an empty temp database, which took about 10 ms on a local disk.

What can look different.

- A vector index build uses more CPU for a shorter time.
- Two builds of the same vectors can give slightly different graphs, so the last results of an approximate search can differ after a rebuild.

Known limits.

- A statement that is cancelled can run up to 32 more instructions.
- One query can follow 16,384 different links and 64 MiB of linked documents. For a filter over many linked records, a `JOIN` reads less.

Upgrading. 0.2.41 opens databases from 0.2.13 to 0.2.40 with no change, and adds no storage format change, so 0.2.40 can open its files. Keep `@romedb/node` and `@romedb/client` at the same version.

Security. The shipping dependency review finds no vulnerabilities. It accepts one informational notice, RUSTSEC-2026-0543: `chrono` is unmaintained. The Turso engine uses it, it has no fixed version, and 0.2.40 ships the same version. See [the review](dependency-security.md) and [qualification](release-0.2.41-qualification.json). No shipping package is new.

The build source is `0698a1dfeac96cf9d0ffdfbf7d6b41a6956aa730`. [Exact-source CI](https://github.com/romedb/romedb/actions/runs/51922357184) passes. All 78 installed verification groups pass on Node 22.0.0 and 24.19.0, CPython 3.10.21, 3.12.3 and 3.14.7, PHP FFI, Go, Swift and .NET, including the upgrades from the 0.2.13 to 0.2.40 packages. The production-profile Rust consumer and the bounded application workload also pass.
