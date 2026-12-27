# RomeDB / RomeQL 0.2.45

Released for Linux x64 on 2026-12-27. [Download the release](https://github.com/romedb/romedb/releases/tag/romedb-v0.2.45).

RomeDB 0.2.45 fixes queries that returned wrong values without an error, accepts more queries, and makes small writes faster. The storage format and the catalog version are the same as in 0.2.44.

**Fixed: queries that returned wrong values.** Earlier versions of RomeDB have these problems.

- **Columns beside one `max()` or `min()`.** They now come from the row that has that value, as in SQLite. Before, they came from another row of the group, so this query could give the title of an older post:

  ```sql
  SELECT author, max(created_at) AS last, title FROM posts GROUP BY author;
  ```

  Record IDs and subqueries beside `max()` or `min()` had the same problem. If your code uses such a query to choose what to change or delete, check the results that you stored.

- **`HAVING` without `GROUP BY` on ordinary tables.** It read its columns as NULL, so `SELECT count(*) FROM t WHERE a = 3 HAVING a = 3` returned no row.
- **`LIMIT` and `OFFSET` of a `UNION ALL` with a part such as `SELECT count(*) ...`.** They did not count the row of that part, so `LIMIT 1` could return two rows.

**New queries.**

- `(SELECT ... UNION SELECT ...)` works as one value and in `EXISTS`, also with `INTERSECT` and `EXCEPT`.
- A subquery in `HAVING` without `GROUP BY` can read a column of the outer table.

**Faster small writes.** Most small commits now flush the disk once instead of twice. On our Linux test machine, one insert took about 4.0 ms instead of 6.6 ms, and 16 inserts at a time reached 1,200 to 1,690 per second instead of about 980. This applies to `openEmbedded` and `romedb serve`. The `.db-log` file beside an open database can now be up to 1 MiB larger than its content.

Known limits.

- A subquery in `HAVING` without `GROUP BY` that uses an aggregate of the outer query, such as `x = max(t.a)`, is refused with an error.
- When a query with `count(*)` or `max()` finds no row, a subquery beside it that reads the outer table gives NULL. SQLite gives the result of that subquery, for example 0.
- A statement that is cancelled can run up to 32 more instructions.
- One query can follow 16,384 different links and 64 MiB of linked documents. For a filter over many linked records, a `JOIN` reads less.

Upgrading. 0.2.45 opens databases from 0.2.13 to 0.2.44 with no change, and adds no storage format change, so 0.2.44 can open its files. Keep `@romedb/node` and `@romedb/client` at the same version.

Security. The shipping dependency review finds no vulnerabilities. It accepts one informational notice, RUSTSEC-2026-0543: `chrono` is unmaintained. The Turso engine uses it, it has no fixed version, and 0.2.44 ships the same version. See [the review](dependency-security.md) and [qualification](release-0.2.45-qualification.json). No shipping package is new.

The build source is `cb33cf968c824e94b7bb0b320c83cebbe50641af`. [Exact-source CI](https://github.com/romedb/romedb/actions/runs/52065997006) passes. All 86 installed verification groups pass on Node 22.0.0 and 24.19.0, CPython 3.10.21, 3.12.3 and 3.14.7, PHP FFI, Go, Swift and .NET, including the upgrades from the 0.2.13 to 0.2.44 packages. The production-profile Rust consumer and the bounded application workload also pass.
