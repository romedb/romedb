# RomeDB / RomeQL 0.2.50

Released on 2026-12-28 for Linux x64, Linux ARM64, macOS on Apple silicon and Windows x64. [Download the release](https://github.com/romedb/romedb/releases/tag/romedb-v0.2.50).

RomeDB 0.2.50 makes small calls faster. There is nothing to change in your code. The storage format and the catalog version are the same as in 0.2.49.

**Faster: statements stay compiled between calls.** Until now, each call compiled its statement again, together with the statements that RomeDB runs for itself. For a read of one row this was about 43% of the engine's time. A connection now keeps up to 128 compiled statements and drops them when the schema changes. Median times on one PC, 0.2.49 against 0.2.50:

| Call | 0.2.49 | 0.2.50 |
| --- | --- | --- |
| `Database`, one row by key | 0.49 ms | 0.24 ms |
| `openEmbedded`, one row by key | 1.02 ms | 0.79 ms |
| `openEmbedded`, update of one row | 1.33 ms | 1.03 ms |
| `romedb serve`, one row by key | 4.9 ms | 4.4 ms |
| `romedb serve`, update of one row | 6.1 ms | 4.9 ms |

More than 3 ms of each `romedb serve` call is the `fetch` of Node.js itself, so its reads gain least. Large queries and bulk loads do not change much. To gain most, send the same text again with other parameters.

Known limits.

- A statement that is cancelled can run up to 32 more instructions.
- One query can follow 16,384 different links and 64 MiB of linked documents. For a filter over many linked records, a `JOIN` reads less.
- `romedb serve --daemon` needs systemd, so it works on Linux only. The Linux ARM64 build needs glibc 2.35 or later. Alpine Linux and Macs with an Intel processor have no build. The Windows and macOS commands are not signed with a developer certificate.

Upgrading. 0.2.50 opens databases from 0.2.13 to 0.2.49 with no change, and adds no storage format change, so 0.2.49 can open its files. Keep `@romedb/node` and `@romedb/client` at the same version.

Security. The shipping dependency review finds no vulnerabilities. It accepts one informational notice, RUSTSEC-2026-0543: `chrono` is unmaintained. The Turso engine uses it, it has no fixed version, and 0.2.49 ships the same version. See [the review](dependency-security.md) and [qualification](release-0.2.50-qualification.json). No shipping package is new.

The build source is `3e86ccd6a48ffe42a458ba09c65365fe5d6a9f13`. [Exact-source CI](https://github.com/romedb/romedb/actions/runs/52322279816) passes. All 96 installed verification groups pass on Node 22.0.0 and 24.19.0, CPython 3.10.21, 3.12.3 and 3.14.7, PHP FFI, Go, Swift and .NET, including the upgrades from the 0.2.13 to 0.2.49 packages. These checks are for Linux x64; the Node test suites also pass on the other three systems. The production-profile Rust consumer and the bounded application workload also pass.
