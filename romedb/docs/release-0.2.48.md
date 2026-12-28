# RomeDB / RomeQL 0.2.48

Released on 2026-12-28 for Linux x64, Linux ARM64, macOS on Apple silicon and Windows x64. [Download the release](https://github.com/romedb/romedb/releases/tag/romedb-v0.2.48).

RomeDB 0.2.48 fixes a query that returned a wrong value without an error, and accepts more subqueries. The storage format and the catalog version are the same as in 0.2.47.

**Fixed: a wrong value beside `max()` or `min()`.** A column that is selected beside `max()` or `min()` comes from the row with that value. When a subquery in `HAVING` used the same `max()` again, the column came from another row:

```sql
SELECT max(a), b FROM t HAVING (SELECT max(t.a)) > 1;
```

`b` now comes from the row with the largest `a`, as in SQLite. Queries without such a subquery were not affected.

**New queries.** These were refused with an error:

- A subquery in `HAVING` or `ORDER BY` that uses a name from the select list, such as `big` in `SELECT max(a) AS big FROM t HAVING EXISTS (SELECT 1 FROM u WHERE x = big)`.
- A subquery that uses a total of the outer query, such as `x = max(t.a)`, also when the subquery has a total of its own, is two levels deep, or is in `FROM` or `UNION`.

Known limits.

- `count(*) AS n` cannot be used as `n` in a subquery. The query is refused with an error.
- A statement that is cancelled can run up to 32 more instructions.
- One query can follow 16,384 different links and 64 MiB of linked documents. For a filter over many linked records, a `JOIN` reads less.
- `romedb serve --daemon` needs systemd, so it works on Linux only. The Linux ARM64 build needs glibc 2.35 or later. Alpine Linux and Macs with an Intel processor have no build. The Windows and macOS commands are not signed with a developer certificate.

Upgrading. 0.2.48 opens databases from 0.2.13 to 0.2.47 with no change, and adds no storage format change, so 0.2.47 can open its files. Keep `@romedb/node` and `@romedb/client` at the same version.

Security. The shipping dependency review finds no vulnerabilities. It accepts one informational notice, RUSTSEC-2026-0543: `chrono` is unmaintained. The Turso engine uses it, it has no fixed version, and 0.2.47 ships the same version. See [the review](dependency-security.md) and [qualification](release-0.2.48-qualification.json). No shipping package is new.

The build source is `75922ab29c362313995211970621453a74cd4400`. [Exact-source CI](https://github.com/romedb/romedb/actions/runs/52191051432) passes. All 92 installed verification groups pass on Node 22.0.0 and 24.19.0, CPython 3.10.21, 3.12.3 and 3.14.7, PHP FFI, Go, Swift and .NET, including the upgrades from the 0.2.13 to 0.2.47 packages. These checks are for Linux x64; the Node test suites also pass on the other three systems. The production-profile Rust consumer and the bounded application workload also pass.
