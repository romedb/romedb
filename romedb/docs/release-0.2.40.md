# RomeDB / RomeQL 0.2.40

Released for Linux x64 on 2026-12-25. [Download the release](https://github.com/romedb/romedb/releases/tag/romedb-v0.2.40).

RomeDB 0.2.40 writes many records in about half the time, and the client now waits by itself while RomeDB Cloud moves a database. The storage format and the catalog version are the same as in 0.2.39.

- **Bulk writes are faster.** One request does repeated work once: it analyses the same text, compiles the same statement and reads the same collection definition a single time. The time for one record in our test:

  | Test | 0.2.39 | 0.2.40 |
  | --- | --- | --- |
  | Rows, all in one `INSERT` | 230 µs | 106 µs |
  | Rows, 250 statements in one request | 415 µs | 102 µs |
  | Articles with a text index | 549 µs | 364 µs |
  | Edges between records | 838 µs | 466 µs |

- **The client waits while a Cloud database moves.** RomeDB Cloud refuses requests for some seconds when a database changes its server. `@romedb/client` sends such a request again until its time limit is nearly over. A write keeps its request ID, so it is applied once. You can remove your own retry loop for this case.
- **`romedb cloud import` takes a database of up to 20 GB**, the size that a Cloud database can have. The limit was 10 GB.

What can look different.

- The Node module and the command line use another memory allocator, mimalloc.
- When one transaction adds several edges from the same record, that record counts once as a changed row, not once for each edge.
- During a move, a call to a Cloud database can take longer instead of failing with status 409. The time limit is `timeoutMs`, 20 seconds unless you set it.

Known limits.

- A statement that is cancelled can run up to 32 more instructions.
- One query can follow 16,384 different links and 64 MiB of linked documents. For a filter over many linked records, a `JOIN` reads less.

Upgrading. 0.2.40 opens databases from 0.2.13 to 0.2.39 with no change, and adds no storage format change, so 0.2.39 can open its files. Keep `@romedb/node` and `@romedb/client` at the same version.

Security. The shipping dependency review finds no vulnerabilities. It accepts one informational notice, RUSTSEC-2026-0543: `chrono` is unmaintained. The Turso engine uses it, it has no fixed version, and 0.2.39 ships the same version. See [the review](dependency-security.md) and [qualification](release-0.2.40-qualification.json). `mimalloc` 0.1.47 and `libmimalloc-sys` 0.1.43 are new.

The build source is `3dc789dd0c7870f9d7c27cc2a488305bfa83463b`. [Exact-source CI](https://github.com/romedb/romedb/actions/runs/51793798946) passes. All 76 installed verification groups pass on Node 22.0.0 and 24.19.0, CPython 3.10.21, 3.12.3 and 3.14.7, PHP FFI, Go, Swift and .NET, including the upgrades from the 0.2.13 to 0.2.39 packages. The production-profile Rust consumer and the bounded application workload also pass.
