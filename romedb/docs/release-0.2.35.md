# RomeDB / RomeQL 0.2.35

Released for Linux x64 on 2026-12-18. [Download the release](https://github.com/romedb/romedb/releases/tag/romedb-v0.2.35).

RomeDB 0.2.35 fixes two faults. The engine, the storage format, the catalog version and the API of `romedb serve` are the same as in 0.2.34.

- **An array or object written as a `SET` value is stored.** Up to 0.2.34, `UPDATE docs SET tags = [5, 6] WHERE ...` reported one changed row and stored null in `tags`, and `INSERT ... ON CONFLICT ... DO UPDATE SET tags = [3, 4]` did the same. The cause: outside an object, `[5, 6]` was read as a bracket-quoted name, and a field that does not exist is null in a collection. An object value, `SET o = {a: 1}`, failed with a parse error. Both now work, in `UPDATE` and in `ON CONFLICT ... DO UPDATE`. The elements are expressions: fields, parameters, record IDs, function calls, nested arrays and objects. A trailing comma is allowed.
- **One meaning changes.** `SET a = [b]` stored a copy of field `b`; it now stores an array that holds the value of `b`. To name a field on the right side of `SET`, write `"b"` or `b`. Bracket-quoted names in other places, also on the left side of `SET` and in `WHERE`, read as before.
- **`romedb serve` lists databases in the order they were made.** The list was sorted by each database's creation time, which is wall-clock time, so a clock that stepped back could put a newer database first. The list now follows the order of creation that the server keeps on disk.

Known limit, not new: a `WHERE` test on a field, also `IS NULL`, fails with `expected scalar or record index value` when a row it examines holds an array or object in that field.

Upgrading. 0.2.35 opens databases from 0.2.13 to 0.2.34 with no change, and adds no storage format change, so 0.2.34 can open its files. Keep `@romedb/node` and `@romedb/client` at the same version. Check your statements for `SET name = [other]` before you upgrade.

Security. The shipping dependency review finds no vulnerabilities. It accepts one informational notice, RUSTSEC-2026-0543: `chrono` is unmaintained. The Turso engine uses it, it has no fixed version, and 0.2.34 ships the same version. See [the review](dependency-security.md) and [qualification](release-0.2.35-qualification.json).

The build source is `37000db2f7248ea6eb19a4916adbf91cb363b4d7`. [Exact-source CI](https://github.com/romedb/romedb/actions/runs/50315446433) passes. All 66 installed verification groups pass on Node 22.0.0 and 24.19.0, CPython 3.10.21, 3.12.3 and 3.14.7, PHP FFI, Go, Swift and .NET, including the upgrades from the 0.2.13 to 0.2.34 packages. The production-profile Rust consumer and the bounded application workload also pass.

The first qualification run stopped at one timing test, `timeout::recovery_tests::expiry_after_mutation_restores_native_and_collection_writes_and_indexes`: a statement with a limit of 200 ms did not reach its first row before the limit, while other work used the machine. The test passes in exact-source CI and passed 30 of 30 times alone on the same build. The second run passed in full, and the figures here are from it.
