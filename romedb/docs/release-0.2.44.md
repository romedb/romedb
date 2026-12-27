# RomeDB / RomeQL 0.2.44

Released for Linux x64 on 2026-12-27. [Download the release](https://github.com/romedb/romedb/releases/tag/romedb-v0.2.44).

RomeDB 0.2.44 fixes uploads of files over 4 GiB from Node.js. The engine, the storage format and the catalog version are the same as in 0.2.43.

- **`db.files.uploadPath(path)` uploads a file on disk.** It reads one part at a time, so the file can be larger than memory and larger than 4 GiB:

  ```js
  const file = await db.files.uploadPath('videos/film.mp4', { mediaType: 'video/mp4' });
  ```

  The upload stops with `UPLOAD_SOURCE` when the file changes meanwhile. It works with RomeDB Cloud and with `romedb serve`, and needs Node.js.

- **Do not use `fs.openAsBlob` for a file over 4 GiB.** Our README showed `db.files.upload(await fs.openAsBlob(path))`. Node.js keeps the size of such a Blob in 32 bits, so a file of 5 GB looks like one of 705 MB. Only that part was stored, and the upload reported success.

If you uploaded files over 4 GiB in this way, compare the `size` of each stored file with your original. Upload the files that differ again. Smaller files and uploads from a browser are not affected.

Known limits.

- `(SELECT ... UNION SELECT ...)` as a value, for example in `ORDER BY`, is refused with an error. So is a `HAVING` without `GROUP BY` whose subquery reads a column of the outer table.
- A statement that is cancelled can run up to 32 more instructions.
- One query can follow 16,384 different links and 64 MiB of linked documents. For a filter over many linked records, a `JOIN` reads less.

Upgrading. 0.2.44 opens databases from 0.2.13 to 0.2.43 with no change, and adds no storage format change, so 0.2.43 can open its files. Keep `@romedb/node` and `@romedb/client` at the same version.

Security. The shipping dependency review finds no vulnerabilities. It accepts one informational notice, RUSTSEC-2026-0543: `chrono` is unmaintained. The Turso engine uses it, it has no fixed version, and 0.2.43 ships the same version. See [the review](dependency-security.md) and [qualification](release-0.2.44-qualification.json). No shipping package is new.

The build source is `b71d7bfcfda3f7369a8320d67bca17ffe6e4bf2d`. [Exact-source CI](https://github.com/romedb/romedb/actions/runs/52046470007) passes. All 84 installed verification groups pass on Node 22.0.0 and 24.19.0, CPython 3.10.21, 3.12.3 and 3.14.7, PHP FFI, Go, Swift and .NET, including the upgrades from the 0.2.13 to 0.2.43 packages. The production-profile Rust consumer and the bounded application workload also pass.
