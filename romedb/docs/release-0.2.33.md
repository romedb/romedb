# RomeDB / RomeQL 0.2.33

Released for Linux x64 on 2026-11-29. [Download the release](https://github.com/romedb/romedb/releases/tag/romedb-v0.2.33).

RomeDB 0.2.33 brings `@romedb/client` and `@romedb/node` up to date with the managed files of RomeDB Cloud: picture sizes, public files and streaming packages. The engine, `romedb serve`, RomeQL and the storage format are the same as in 0.2.32.

- **`waitForJob` ends at a skipped picture size.** RomeDB Cloud can now make a set of picture sizes from each uploaded picture, for `srcset`. An image job whose recipe has `skipLarger: true` makes no file when the picture is not larger than the size, and ends as `'skipped'`, with `reason`. In 0.2.32, `db.files.waitForJob` waited for such a job until `RDB_TIMEOUT`. It now returns it, like a job that is ready, failed or canceled.
- **Types for picture sizes.** `ImageRecipe` has `skipLarger`, `FileJob.state` has `'skipped'` and `FileJob.reason`, and `db.files.derivatives` gives `responsive` on RomeDB Cloud: a picture's sizes in each format, narrowest first, with the `srcset` text when the picture is public.
- **Types for public files and streaming.** `db.files.update(id, { visibility: 'public' })` makes a file public on RomeDB Cloud (on a paid plan); `ManagedFile` has `visibility`, `publicUrl` and `embedUrl`, and the media recipe has `output: 'hls'` for a streaming package.

Upgrading. 0.2.33 opens databases from 0.2.13 to 0.2.32 with no change, and adds no storage format change, so 0.2.32 can open its files. Keep `@romedb/node` and `@romedb/client` at the same version.

Security. The shipping dependency review finds no vulnerabilities. It accepts one informational notice, RUSTSEC-2026-0543: `chrono` is unmaintained. The Turso engine uses it, it has no fixed version, and 0.2.32 ships the same version. See [the review](dependency-security.md) and [qualification](release-0.2.33-qualification.json). This release adds no dependency.

The build source is `95c8b86837e84e83bfed5258f55a805cee0784c0`. [Exact-source CI](https://github.com/romedb/romedb/actions/runs/46237621308) passes. All 62 installed verification groups pass on Node 22.0.0 and 24.19.0, CPython 3.10.21, 3.12.3 and 3.14.7, PHP FFI, Go, Swift and .NET, including the upgrades from the 0.2.13 to 0.2.32 packages. The production-profile Rust consumer and the bounded application workload also pass.
