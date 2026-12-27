# RomeDB / RomeQL 0.2.47

Released on 2026-12-27 for Linux x64, Linux ARM64, macOS on Apple silicon and Windows x64. [Download the release](https://github.com/romedb/romedb/releases/tag/romedb-v0.2.47).

RomeDB 0.2.47 fixes queries that returned wrong values without an error, and adds packages for three more systems. The storage format and the catalog version are the same as in 0.2.46.

**Fixed: queries that returned wrong values.** Earlier versions of RomeDB have this problem. When a nested `WITH` query had the same name as an outer one, a subquery inside it read the outer query:

```sql
WITH a AS (SELECT 1 AS x)
SELECT (WITH a AS (SELECT 2 AS x) SELECT (SELECT x FROM a));
```

This returned 1. It returns 2 now, as in SQLite. Some of these queries did not end, or were refused with "circular reference". Queries in which every `WITH` name is used once were not affected.

**New: packages for macOS, Windows and Linux ARM64.** `npm install @romedb/node` brings the engine for your system. This release also has the `romedb` command for each system, as `romedb-0.2.47-darwin-arm64.tar.gz`, `romedb-0.2.47-win32-x64.zip` and `romedb-0.2.47-linux-arm64.tar.gz`.

- The Node test suites pass on each system. The Windows and Linux ARM64 packages are built by GitHub's machines, and the macOS package on our own Mac, from the same source commit. The workload, crash and upgrade tests run on Linux x64 only.
- The Linux ARM64 build needs glibc 2.35 or later. Alpine Linux and Macs with an Intel processor have no build.
- `romedb serve --daemon` needs systemd, so it works on Linux only.
- The Windows and macOS commands are not signed with a developer certificate, so the system can ask before it runs a downloaded file.
- npm downloads the build as an optional dependency. Do not install with `--omit=optional`.

**New queries.** These were refused with an error:

- A `UNION` query inside `EXISTS` or `FROM` with a subquery that reads the outer query.
- A table query between two collections, when it reads a field of the outer collection and has a subquery on another collection.
- A `WITH` query that reads a subquery in `FROM`, or that has its own `WITH` which reads an outer `WITH` query.

Known limits.

- A subquery in `HAVING` without `GROUP BY` that uses an aggregate of the outer query, such as `x = max(t.a)`, is refused with an error.
- A statement that is cancelled can run up to 32 more instructions.
- One query can follow 16,384 different links and 64 MiB of linked documents. For a filter over many linked records, a `JOIN` reads less.

Upgrading. 0.2.47 opens databases from 0.2.13 to 0.2.46 with no change, and adds no storage format change, so 0.2.46 can open its files. Keep `@romedb/node` and `@romedb/client` at the same version.

Security. The shipping dependency review finds no vulnerabilities. It accepts one informational notice, RUSTSEC-2026-0543: `chrono` is unmaintained. The Turso engine uses it, it has no fixed version, and 0.2.46 ships the same version. See [the review](dependency-security.md) and [qualification](release-0.2.47-qualification.json). No shipping package is new for Linux x64. The macOS and Windows packages also hold a few libraries for their system, without a finding; their licenses are in `SYSTEM_NOTICES.md`.

The build source is `e8ef0e4dd07dee28f18dcf9451f3f5939ccd4a29`. [Exact-source CI](https://github.com/romedb/romedb/actions/runs/52117565793) passes. All 90 installed verification groups pass on Node 22.0.0 and 24.19.0, CPython 3.10.21, 3.12.3 and 3.14.7, PHP FFI, Go, Swift and .NET, including the upgrades from the 0.2.13 to 0.2.46 packages. These checks are for Linux x64. The production-profile Rust consumer and the bounded application workload also pass.
