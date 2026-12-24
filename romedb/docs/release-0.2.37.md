# RomeDB / RomeQL 0.2.37

Released for Linux x64 on 2026-12-24. [Download the release](https://github.com/romedb/romedb/releases/tag/romedb-v0.2.37).

RomeDB 0.2.37 fixes a security fault in JavaScript functions, follows record links in plain field paths, runs as a service with one option, and is faster in many places. The storage format and the catalog version are the same as in 0.2.36.

**Upgrade first if people you do not trust can create functions in your database.** `CREATE FUNCTION ... LANGUAGE JAVASCRIPT` runs in QuickJS-NG, and the version in 0.2.36 has memory errors that ordinary JavaScript can reach ([RUSTSEC-2026-0709](https://rustsec.org/advisories/RUSTSEC-2026-0709.html)). Such a function could leave the sandbox and run code in the process of the database. 0.2.37 moves `rquickjs` from 0.13.0 to 0.15.0, which has the fixes. Earlier releases than 0.2.36 were not checked; treat them as affected. A database whose functions you wrote yourself is not exposed by this.

- **A plain path follows record links.** `SELECT p.title, p.author.name FROM posts p WHERE p.author.team.city = 'Hanoi'` reads `name` from the record that `p.author` links to. Up to 0.2.36 the path ended at the link and gave null, with no error. It works in every clause of a SELECT, in subqueries, in the WHERE clause and RETURNING list of a write, and in the source of INSERT SELECT. `CHECK` rules, computed fields and index keys still stop at the link. **A query that relied on the null now gets the linked value.**
- **`romedb serve app.romedb --daemon` runs the server as a systemd service** that starts with the computer. It checks that the server can start before it writes anything, then prints the address, the token file and the commands for status and log. `--name` sets the name of the service, `--remove-daemon` removes it, and `--check` starts the server once and stops it. A busy port now gives a clear message.
- **Faster.** Medians of three rounds on one machine, embedded in Node.js, before the parts of this release were joined:

  | Test | 0.2.36 | 0.2.37 |
  |---|---|---|
  | Load 20,000 edges | 51.1 s | 14.1 s |
  | Vector search, top 10 | 39.5 ms | 7.3 ms |
  | GROUP BY over 50,000 documents | 528 ms | 303 ms |
  | Load 50,000 articles with a full-text index | 33.5 s | 21.6 s |
  | Inserts, 16 at once | 87/s | 140/s |
  | `romedb serve`, `SELECT 1` | 13.5 ms | 4.5 ms |
  | `romedb serve`, reads by ID, 16 at once | 296/s | 1,039/s |

Known limits.

- `romedb serve` can use more memory while it is idle: it keeps up to four connections open, and each can hold a vector index.
- A statement that is cancelled can run up to 32 more instructions.
- One query can follow 16,384 different links and 64 MiB of linked documents. For a filter over many linked records, a `JOIN` reads less.
- `CREATE INDEX` on a table that already holds about 1,000,000 rows fails through `openEmbedded` and `romedb serve` with "request work limit exceeded". 0.2.36 does the same. The `Database` API builds the index.
- `--daemon` was tried as a normal user on Ubuntu 24.04. The form with root, which makes a system service, was not tried on a real server.

Upgrading. 0.2.37 opens databases from 0.2.13 to 0.2.36 with no change, and adds no storage format change, so 0.2.36 can open its files. Keep `@romedb/node` and `@romedb/client` at the same version.

Security. With the JavaScript engine update, the shipping dependency review finds no vulnerabilities. It accepts one informational notice, RUSTSEC-2026-0543: `chrono` is unmaintained. The Turso engine uses it, it has no fixed version, and 0.2.36 ships the same version. See [the review](dependency-security.md) and [qualification](release-0.2.37-qualification.json).

The build source is `9618118ba2d07dc9c131dd2cf9c31b8b92fb5efb`. [Exact-source CI](https://github.com/romedb/romedb/actions/runs/51508865833) passes. All 70 installed verification groups pass on Node 22.0.0 and 24.19.0, CPython 3.10.21, 3.12.3 and 3.14.7, PHP FFI, Go, Swift and .NET, including the upgrades from the 0.2.13 to 0.2.36 packages. The production-profile Rust consumer and the bounded application workload also pass.
