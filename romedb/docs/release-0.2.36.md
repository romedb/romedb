# RomeDB / RomeQL 0.2.36

Released for Linux x64 on 2026-12-21. [Download the release](https://github.com/romedb/romedb/releases/tag/romedb-v0.2.36).

RomeDB 0.2.36 makes searches on a large full-text index read much less of the file, and fixes one fault. The storage format, the catalog version and the API of `romedb serve` are the same as in 0.2.35.

- **Full-text searches on a large index read less.** On a 1.95 GB file with 400,000 documents and a 347 MB index, the first search in a new process took 2.5 to 2.9 s instead of 4.3 to 5.2 s when the file was not in the operating system's cache, and 1.03 s instead of 2.64 s when it was. Each later search read 3.7 MB of the file instead of 760 MB, and 21 searches for one word in one process took 1.24 s instead of 9.45 s. The peak memory of that search went from 872 MB to 402 MB. Two engine changes do this. An open of a full-text index takes its segments from the searcher that the process already holds, where it read them again before. An index seek compares the columns that lie on the page before it reads overflow pages; this second change applies to every index with long values.
- **A null test answers on a field that holds an array, an object or a vector.** Up to 0.2.35, `SELECT * FROM docs WHERE tags IS NULL` failed with `expected scalar or record index value` when a row held an array or an object in `tags`. `IS NULL`, `IS NOT NULL`, `ISNULL` and `NOTNULL` now follow the rule of `COUNT(field)`: an array, object, record, binary value or vector is not null, also when it is empty. A missing field and an explicit null are null. `CHECK (profile IS NOT NULL)` had the same fault and rejected every object; it now accepts one.
- **One message changes.** A comparison or an ordering of such a value still fails, as the contract says, and never drops the row silently. The message now names the field and the kind of value: `field "tags": an array cannot be compared, sorted, indexed or used as a scalar value`. The error code is the same, `RDB_ENGINE`.

Known limits. When the value reaches the comparison through a function or arithmetic (`length(o)`, `tags + 1`), the message does not name the field. A null test on a field costs two function calls a row in place of one; the difference is not measured.

Upgrading. 0.2.36 opens databases from 0.2.13 to 0.2.35 with no change, and adds no storage format change, so 0.2.35 can open its files. Keep `@romedb/node` and `@romedb/client` at the same version.

Security. The shipping dependency review finds no vulnerabilities. It accepts one informational notice, RUSTSEC-2026-0543: `chrono` is unmaintained. The Turso engine uses it, it has no fixed version, and 0.2.35 ships the same version. See [the review](dependency-security.md) and [qualification](release-0.2.36-qualification.json).

The build source is `2660acf48f73508e6bf5da6624bad31f3b273906`. [Exact-source CI](https://github.com/romedb/romedb/actions/runs/50743507246) passes. All 68 installed verification groups pass on Node 22.0.0 and 24.19.0, CPython 3.10.21, 3.12.3 and 3.14.7, PHP FFI, Go, Swift and .NET, including the upgrades from the 0.2.13 to 0.2.35 packages. The production-profile Rust consumer and the bounded application workload also pass.
