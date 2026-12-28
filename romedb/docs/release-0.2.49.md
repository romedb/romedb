# RomeDB / RomeQL 0.2.49

Released on 2026-12-28 for Linux x64, Linux ARM64, macOS on Apple silicon and Windows x64. [Download the release](https://github.com/romedb/romedb/releases/tag/romedb-v0.2.49).

RomeDB 0.2.49 lets a vector search trade accuracy for speed, and lets a subquery use the name of a `count(*)`. The storage format and the catalog version are the same as in 0.2.48.

**New: choose how many candidates a vector search looks at.** `search::vector` takes an optional fifth argument, from 1 to 10,000. Without it, the number is 512, as before, so existing searches do not change:

```sql
SELECT id, distance FROM search::vector('notes_vec', $query, 10, NULL, 128);
```

Fewer candidates take less time and can miss more of the true nearest vectors. In our test with 20,000 vectors of 384 numbers and the nearest 10, a search took about 5.3 ms with 512 candidates and 3.6 ms with 128. Both found practically all of the nearest vectors on data with structure, as embeddings usually have. On random vectors, 512 found 97.5% and 128 found 69%. Measure it on your own data before you lower the number.

The fourth argument is the list of allowed IDs. Write `NULL` there to search all records. A parameter that is null there is still an error, so that a restricted search cannot become a search of everything by mistake.

**New: `count(*) AS n` can be used as `n` in a subquery.** This was refused with an error:

```sql
SELECT a, count(*) AS n FROM t GROUP BY a HAVING EXISTS (SELECT 1 FROM u WHERE x = n);
```

Known limits.

- A statement that is cancelled can run up to 32 more instructions.
- One query can follow 16,384 different links and 64 MiB of linked documents. For a filter over many linked records, a `JOIN` reads less.
- `romedb serve --daemon` needs systemd, so it works on Linux only. The Linux ARM64 build needs glibc 2.35 or later. Alpine Linux and Macs with an Intel processor have no build. The Windows and macOS commands are not signed with a developer certificate.

Upgrading. 0.2.49 opens databases from 0.2.13 to 0.2.48 with no change, and adds no storage format change, so 0.2.48 can open its files. Keep `@romedb/node` and `@romedb/client` at the same version.

Security. The shipping dependency review finds no vulnerabilities. It accepts one informational notice, RUSTSEC-2026-0543: `chrono` is unmaintained. The Turso engine uses it, it has no fixed version, and 0.2.48 ships the same version. See [the review](dependency-security.md) and [qualification](release-0.2.49-qualification.json). No shipping package is new.

The build source is `3782170a67748c314df36092ca2aa9c0bc3cf6c3`. [Exact-source CI](https://github.com/romedb/romedb/actions/runs/52276562345) passes. All 94 installed verification groups pass on Node 22.0.0 and 24.19.0, CPython 3.10.21, 3.12.3 and 3.14.7, PHP FFI, Go, Swift and .NET, including the upgrades from the 0.2.13 to 0.2.48 packages. These checks are for Linux x64; the Node test suites also pass on the other three systems. The production-profile Rust consumer and the bounded application workload also pass.
