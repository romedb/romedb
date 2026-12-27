# RomeDB / RomeQL 0.2.43

Released for Linux x64 on 2026-12-27. [Download the release](https://github.com/romedb/romedb/releases/tag/romedb-v0.2.43).

RomeDB 0.2.43 fixes grouped queries that returned too few rows, too many rows, or rows in the wrong order. The storage format and the catalog version are the same as in 0.2.42.

- **Subqueries after `GROUP BY` read every column of the grouped table.** A subquery in `HAVING` or `ORDER BY` did not get the value of a column that the query does not select. So this query found no groups, without an error:

  ```sql
  SELECT sum(amount) FROM orders
  GROUP BY customer
  HAVING EXISTS (SELECT 1 FROM vip WHERE vip.customer = orders.customer);
  ```

  `HAVING customer IN (SELECT ...)` and `HAVING EXISTS (SELECT ... UNION SELECT ...)` also found no groups, `HAVING NOT EXISTS` returned every group, and `ORDER BY (SELECT ...)` did not sort. Earlier releases have the same problem. If you added the column to the `SELECT` list to avoid it, you can remove it.

Known limits.

- `(SELECT ... UNION SELECT ...)` as a value, for example in `ORDER BY`, is refused with an error, as before. So is a `HAVING` without `GROUP BY` whose subquery reads a column of the outer table.
- A statement that is cancelled can run up to 32 more instructions.
- One query can follow 16,384 different links and 64 MiB of linked documents. For a filter over many linked records, a `JOIN` reads less.

Upgrading. 0.2.43 opens databases from 0.2.13 to 0.2.42 with no change, and adds no storage format change, so 0.2.42 can open its files. Keep `@romedb/node` and `@romedb/client` at the same version.

Security. The shipping dependency review finds no vulnerabilities. It accepts one informational notice, RUSTSEC-2026-0543: `chrono` is unmaintained. The Turso engine uses it, it has no fixed version, and 0.2.42 ships the same version. See [the review](dependency-security.md) and [qualification](release-0.2.43-qualification.json). No shipping package is new.

The build source is `057f3e08321a00ee840c9ea5ee35f25d1fb20136`. [Exact-source CI](https://github.com/romedb/romedb/actions/runs/52032520822) passes. All 82 installed verification groups pass on Node 22.0.0 and 24.19.0, CPython 3.10.21, 3.12.3 and 3.14.7, PHP FFI, Go, Swift and .NET, including the upgrades from the 0.2.13 to 0.2.42 packages. The production-profile Rust consumer and the bounded application workload also pass.
