# RomeDB / RomeQL 0.2.42

Released for Linux x64 on 2026-12-26. [Download the release](https://github.com/romedb/romedb/releases/tag/romedb-v0.2.42).

RomeDB 0.2.42 groups rows in about half to three quarters of the time, and vector search takes about a quarter less. The storage format and the catalog version are the same as in 0.2.41.

- **Faster queries.** The times are medians of the [benchmark on our website](https://romedb.com/compare/surrealdb#benchmark), with the database on a disk:

  | Test | 0.2.41 | 0.2.42 |
  | --- | --- | --- |
  | Group documents | 276 ms | 201 ms |
  | Group rows | 47 ms | 25 ms |
  | Vector search | 6.0 ms | 4.6 ms |

  A join of 100,000 rows without an index went from 347 to 206 ms, measured with the database in memory. Single reads, text search and index builds take about the same time as before.

- **Inserts use less processor time, but do not finish sooner on a disk.** With the database in memory, an insert of one article went from 7.2 to 3.8 ms. On a disk, the wait until the data is stored is the largest part, and an insert takes about 9 ms with both versions. Earlier text of these notes gave the times in memory without saying so.
- **`GROUP BY` keeps one row per group.** It sorted every row first. This applies to `count`, `sum`, `total`, `avg`, `min` and `max`.
- **Joins without an index stay in memory.** They wrote temporary files as soon as they needed more than 32 KB. The limit is now 64 MB for each join.

What can look different.

- Each connection keeps up to 32 MB of the database file in memory, and each sort holds up to 32 MB before it writes to disk. Both limits were about 8 MB. A query with several large sorts can use a few hundred MB.
- A query that groups rows without `ORDER BY` still returns the groups in key order. When it also selects a column that is neither grouped nor aggregated, the value can come from another row of the group than before if the query joins tables.

Known limits.

- A statement that is cancelled can run up to 32 more instructions.
- One query can follow 16,384 different links and 64 MiB of linked documents. For a filter over many linked records, a `JOIN` reads less.
- `HAVING EXISTS (...)` can find no groups when its subquery reads a column of the grouped table that the query does not select. Add that column to the `SELECT` list. Earlier releases do the same.

Upgrading. 0.2.42 opens databases from 0.2.13 to 0.2.41 with no change, and adds no storage format change, so 0.2.41 can open its files. Keep `@romedb/node` and `@romedb/client` at the same version.

Security. The shipping dependency review finds no vulnerabilities. It accepts one informational notice, RUSTSEC-2026-0543: `chrono` is unmaintained. The Turso engine uses it, it has no fixed version, and 0.2.41 ships the same version. See [the review](dependency-security.md) and [qualification](release-0.2.42-qualification.json). No shipping package is new.

The build source is `ee6423a2fe966b8438d112738bc88cd8c2311dba`. [Exact-source CI](https://github.com/romedb/romedb/actions/runs/51955346243) passes. All 80 installed verification groups pass on Node 22.0.0 and 24.19.0, CPython 3.10.21, 3.12.3 and 3.14.7, PHP FFI, Go, Swift and .NET, including the upgrades from the 0.2.13 to 0.2.41 packages. The production-profile Rust consumer and the bounded application workload also pass.
