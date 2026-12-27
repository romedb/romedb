# RomeDB / RomeQL 0.2.46

Released for Linux x64 on 2026-12-27. [Download the release](https://github.com/romedb/romedb/releases/tag/romedb-v0.2.46).

RomeDB 0.2.46 fixes a read query that could stop an app with `openEmbedded`, and queries that returned wrong values without an error. The storage format and the catalog version are the same as in 0.2.45.

**Fixed: a query that stopped the app.** Earlier versions of RomeDB have this problem. A query with `count(*)` or another aggregate that found no row, beside `IN` with a subquery that reads the outer table, ended the Node.js process of an app with `openEmbedded`:

```sql
SELECT count(*), 5 IN (SELECT y FROM o WHERE x = t.a) FROM t WHERE a = 99;
```

In `romedb serve`, only this query failed, with status 503. Other requests were not affected.

**Fixed: queries that returned wrong values.**

- **`LEFT JOIN` rows without a match, in a search with an index.** A comparison such as `n.x > t.id` returned every row of the index when `t` had no row, because the primary key counted as never NULL. It returns no row now, as in SQLite. This also applies to other `NOT NULL` columns, and to subqueries that read `t`.
- **Subqueries beside an aggregate that found no row.** In `SELECT count(*), (SELECT count(*) FROM o WHERE x = t.a) FROM t WHERE a = 99`, the second value was NULL. It is 0 now, as in SQLite. Such a subquery now also runs once, not once for each row.

**New queries.** A subquery in `FROM` can read a column of the outer query. Before, it was refused with "no such table":

```sql
SELECT id, (SELECT sum(y) FROM (SELECT y FROM o WHERE x > t.id ORDER BY y LIMIT 3)) FROM t;
```

It works in reads and in writes, with tables and with collections.

Known limits.

- A subquery in `HAVING` without `GROUP BY` that uses an aggregate of the outer query, such as `x = max(t.a)`, is refused with an error.
- In a `UNION` query inside `EXISTS` or `FROM`, a subquery that reads the outermost query can be refused with "no such table". Write it as a `JOIN`.
- A statement that is cancelled can run up to 32 more instructions.
- One query can follow 16,384 different links and 64 MiB of linked documents. For a filter over many linked records, a `JOIN` reads less.

Upgrading. 0.2.46 opens databases from 0.2.13 to 0.2.45 with no change, and adds no storage format change, so 0.2.45 can open its files. Keep `@romedb/node` and `@romedb/client` at the same version.

Security. The shipping dependency review finds no vulnerabilities. It accepts one informational notice, RUSTSEC-2026-0543: `chrono` is unmaintained. The Turso engine uses it, it has no fixed version, and 0.2.45 ships the same version. See [the review](dependency-security.md) and [qualification](release-0.2.46-qualification.json). No shipping package is new.

The build source is `5509a5db9e6f91122a0db0afe07e0d1d9a7584d9`. [Exact-source CI](https://github.com/romedb/romedb/actions/runs/52086400068) passes. All 88 installed verification groups pass on Node 22.0.0 and 24.19.0, CPython 3.10.21, 3.12.3 and 3.14.7, PHP FFI, Go, Swift and .NET, including the upgrades from the 0.2.13 to 0.2.45 packages. The production-profile Rust consumer and the bounded application workload also pass.
