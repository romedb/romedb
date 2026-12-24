# RomeDB / RomeQL 0.2.38

Released for Linux x64 on 2026-12-24. [Download the release](https://github.com/romedb/romedb/releases/tag/romedb-v0.2.38).

RomeDB 0.2.38 runs embedded reads at the same time, makes inserts that arrive together about three times as fast, and removes the built-in work limits from databases that you run yourself. The storage format and the catalog version are the same as in 0.2.37.

- **Your own database has no built-in work limits.** `openEmbedded` and `romedb serve` refused a request that read more than 1,000,000 rows, changed more than 100,000 or ran more than 10,000,000 steps, so a table with about 1,000,000 rows could not be indexed, grouped or updated. Those limits now apply only to RomeDB Cloud. Set `workLimits` on a request to limit it yourself. `romedb serve` still stops a request after 15 seconds; `--timeout SECONDS` (1 to 600) changes that.
- **Embedded reads run at the same time.** `openEmbedded` starts up to three more read workers when a read would have to wait, so a slow read no longer holds up the others. `info()` reports `limits.activeRequests: 4`; it was 1. Each extra worker used 14 to 80 MB in our tests and stops after 30 seconds without work. A read still contains every write that the same client sent before it, awaited or not.
- **Inserts of one transaction share a full-text segment**, and segments merge at better moments. This is most of the gain for inserts that arrive together.
- **Faster.** Medians of three rounds on one machine, embedded in Node.js, before the version bump:

  | Test | 0.2.37 | 0.2.38 |
  |---|---|---|
  | Reads by ID, 16 at once | 1,046/s | 3,096/s |
  | Inserts, 16 at once | 139/s | 476/s |

  The other tests of the benchmark did not change clearly.

What can look different.

- With several reads running, a read can sometimes include a write that was sent just after it (2 of 300 tries). The `sequence` of the result always matches the data in it.
- A schema change waits for running reads to end, and so does a write once the log holds 16 MiB. The timeout of the write does not end that wait.
- `last_insert_rowid()` and `changes()` belong to one connection. A separate read can use another one, so use `RETURNING` in the write.
- An error while a full-text segment is built can now be reported by `COMMIT`, `RELEASE` or the next search, not by the insert.
- With 40,000 to 50,000 articles, about 1 insert in 1,500 merges larger text segments and takes 300 to 500 ms.
- Rust: `execute_atomic_requests` is now `execute_atomic_owner_requests`, and its requests have only the limits that they set.

Known limits.

- A statement that is cancelled can run up to 32 more instructions.
- One query can follow 16,384 different links and 64 MiB of linked documents. For a filter over many linked records, a `JOIN` reads less.

Upgrading. 0.2.38 opens databases from 0.2.13 to 0.2.37 with no change, and adds no storage format change, so 0.2.37 can open its files. Keep `@romedb/node` and `@romedb/client` at the same version.

Security. The shipping dependency review finds no vulnerabilities. It accepts one informational notice, RUSTSEC-2026-0543: `chrono` is unmaintained. The Turso engine uses it, it has no fixed version, and 0.2.37 ships the same version. See [the review](dependency-security.md) and [qualification](release-0.2.38-qualification.json).

The build source is `095f5ad5a92680352c0c9061e476f36fba07d15f`. [Exact-source CI](https://github.com/romedb/romedb/actions/runs/51566566794) passes. All 72 installed verification groups pass on Node 22.0.0 and 24.19.0, CPython 3.10.21, 3.12.3 and 3.14.7, PHP FFI, Go, Swift and .NET, including the upgrades from the 0.2.13 to 0.2.37 packages. The production-profile Rust consumer and the bounded application workload also pass.
