# RomeDB service and shared client contract

Version 1. Defined 2026-10-11 for the Studio implementation. This document is a
contract shipped in RomeDB 2.3.0. The existing
2.2.0 embedded APIs and script-batch semantics remain unchanged.
Cloud query/read responses separately advertise `x-romedb-query-version: 2` for
SDK-tagged Record keys and confirmed typed errors. Resource URLs remain `/v1`;
`readVersion: 2` defines fresh-read execution. The SDK rejects unknown advertised
response versions and preserves dispatched writes as uncertain for exact recovery.

## Commands and ownership

The new public executable is `romedb`; keep `romedb-cli` as a compatibility name.
Both names use the same CLI implementation and preserve existing commands.

```sh
romedb serve app.romedb --port 4321
romedb serve new.romedb --create
```

`serve` runs in the foreground, owns one file, and defaults to `127.0.0.1:4321`.
Opening a missing file fails unless `--create` is explicit. Creation fails if the
file already exists. New service databases use MVCC. Existing WAL files fail with
migration guidance. They are never converted during an ordinary open. The explicit
`migrate-to-mvcc SOURCE OUTPUT_DIRECTORY --backup BACKUP_DIRECTORY` command preserves
the source and verifies a private backup before converting a working copy.
`restore-migration BACKUP_DIRECTORY RECOVERY_DIRECTORY` restores that verified
backup to a new WAL database. See the [migration procedure](service-migration.md)
for audit limits, failure handling, and the paired main-file/journal publication.

An application and Studio connect through the service when they share a live
file. Embedded access remains available when one application owns the file.
Embedded files (`openEmbedded`), the service and Cloud all use MVCC, so a file
moves between them without conversion. No multiprocess access is part of this
contract: one OS process owns a file at a time.
Service opens require a regular file with one link. Reject symlink and hard-link
aliases before opening the engine, because an alias can select a different journal.

The service creates a random bearer token in a file readable only by its owner.
Startup prints the database URL and token-file path, never the token. Reuse the
protected token on restart. Reject insecure token files, symlinks and accidental
replacement of existing credentials. Require an explicit token-file override for
managed credentials. Never put a token in a URL or ordinary log.

## Running in the background

```sh
romedb serve app.romedb --create --daemon
romedb serve app.romedb --port 4400 --daemon
romedb serve app.romedb --remove-daemon
```

On Linux with systemd, `--daemon` writes a unit for this command, enables it, starts it,
and returns when the port answers. It works with one database and with `--directory`.
The service is named `romedb-` and the file name without its extension, or the value of
`--name`. Repeating the command replaces its own unit, for example with another port. A
unit that serves another database, or that this command did not write, is never replaced.

- Without root it is a user service in `~/.config/systemd/user`. The command also asks
  for lingering, so that the service runs without a login, and prints the command to
  enter when the system wants a password for that.
- With root it is a system service in `/etc/systemd/system`. It runs as the owner of the
  folder that holds the database. A folder that belongs to root is refused.

Before a unit is written, the server starts once with `--check` as the account of the
service: it opens the port, the file and the token, prints the addresses and stops. If
that or the start fails, the earlier service continues and no new one is left behind.
The unit keeps `--timeout`, and systemd waits 45 seconds longer than it for a stop.
`--remove-daemon` stops the service and deletes the unit. It keeps the database, its log
and the token file. A service keeps running the old program after an update of the
`romedb` command until it is restarted.

## Directory of databases

```sh
romedb serve --directory storage/sites --create
```

`--directory DIR` serves every `DIR/{id}.romedb` file (a lowercase UUID v4 name)
behind one token, with RomeDB Cloud's organization routes on
`http://127.0.0.1:PORT/v1/organizations/{org}`. Startup prints that organization URL
and the token-file path; the token file defaults to `DIR/romedb.token`. `--create`
makes a missing directory (mode 0700); it never creates database files. A database
created through the API is mode 0600, and so are its WAL file and MVCC log.
`DIR/romedb-directory.json` keeps the local organization ID and each database's
name and creation time. `DIR/romedb-directory.lock` keeps a second `serve` off the
same directory. While `serve` runs it owns the directory: do not open its files from
another process.

| Method and path | Reply |
| --- | --- |
| `GET .../databases` | 200 `{databases: [entry]}`, in the order the databases were made |
| `POST .../databases` `{name}` | 201 `entry` for a new MVCC database; the same name returns the existing one |
| `GET .../databases/{id}` | 200 `entry` plus the service details (`sequence`, `serviceVersion`, `engineVersion`, `journalMode`, `capabilities`, `limits`) |
| `DELETE .../databases/{id}` | 204; closes the database and removes its file and journal files |
| `POST .../databases/{id}/read` and `/query` | the service protocol below, per database |
| `POST .../databases` `{name, from, emptyTables}` | 201 `entry` for a copy of `from` with a new identity; `emptyTables` is optional. A name in use gets 409, not the existing database |
| `GET .../databases/{id}/file` | 200 with the database as a `.romedb` file; see [Database files](#database-files) |

An entry is `{id, name, organizationId, status: "active", createdAt, updatedAt,
nameRevision: 0, url}`, the same fields as Cloud; `url` ends in `/query`. Names
follow Cloud's rule: 1 to 48 characters of `a-z`, `0-9` and `-`, starting with a
letter. Management errors use Cloud's `{"error": "message"}` body; `/read`,
`/query` and `/file` errors keep the service body. A deletion with requests in progress gets
503 and can be retried.

At most `--max-open` databases (1 to 1024, default 32) stay open. Opening one more
checkpoints and closes the least recently used idle database; when every open
database has requests in progress the request gets 503 `RDB_BUSY`. Stopping the
service checkpoints every open database, so the files open in `openEmbedded`
without a log to replay.

A `{id}.romedb` file that the manifest does not name, for example one created by
`openEmbedded`, is listed with the name `db-{id}`, and the service stores its
identity on first open. A file whose stored identity differs from its file name
(a copied or renamed database) is refused with 409, and a WAL file with the
`migrate-to-mvcc` guidance. Other files in the directory are ignored.

The Node client accepts these database URLs. On a loopback host it reads the
details at connect: `serviceVersion: 1` means a local service, so it negotiates
capabilities and uses 64 KiB requests; Cloud running locally keeps the Cloud
format. `service/tests/directory-sdk.cjs [BINARY]` runs the whole flow against the
CLI: management, the client, the same files in `openEmbedded`, and back.

## URL and authentication

Use `Authorization: Bearer <token>` for all database endpoints. No cookies or
browser origins are accepted by the database service. Studio connects from its
Node backend. The service binds only to loopback in this release.

There is one exception for browser origins: the routes of [local files](local-files.md)
that a page calls to upload and show a file. These are the status, part URLs, completion
and abort of one upload session, which take that session's token, and the signed URLs
that store a part and download a file, which take no token. They reply to `OPTIONS` and
send `access-control-allow-origin: *`. They still refuse any `Host` that is not this
server on loopback. The routes that take a token refuse a cookie; the signed URLs ignore
one, because a browser sends a page's cookies to every port of its host name. Every other route, file routes included, refuses a request
that has an `Origin` or `Sec-Fetch-Site` header.

After discovering the database ID, the shared client sends
`X-RomeDB-Database-ID: <id>` on subsequent requests. Prepared writes use the ID
saved with that request. The local service rejects a mismatched or repeated ID
header before reading the body or executing SQL. This protects saved requests
when another database replaces an owner at the same port, even with a reused token.
Raw local callers can omit the header when they intentionally target the current
owner. Callers that retain requests across sessions must send the saved ID.
Cloud database identity is also bound by its stable UUID route.

| Configuration | Normalized database URL |
| --- | --- |
| `http://127.0.0.1:4321` | `http://127.0.0.1:4321/v1/database` |
| Local full URL | `http://127.0.0.1:4321/v1/database` |
| Cloud full URL | `https://cloud.romedb.com/v1/organizations/{org}/databases/{db}` |
| Cloud dashboard query URL | Same scoped URL with its final `/query` removed |
| `romedb://` URL | The same URL with `romedb://` replaced by `https://`, then normalized as above |

Accept only HTTPS (or its `romedb://` alias) or HTTP on explicit loopback hosts. Reject URL credentials,
query strings and fragments. Do not follow redirects with a database credential.
Versioned paths are mandatory; do not infer organization/database identity from
unverified token claims. Cloud database JWTs require the stable UUID route.

GET the database URL for its stable `id` and current `sequence`. POST `/read` and
`/query` relative to that URL. Local details additionally report `serviceVersion:1`,
capabilities, finite limits, and the journal mode. Local services from 2.7.0 and
Cloud also report `engineVersion`, the RomeDB release of the engine; a client must
accept details without it from older services. Cloud details currently have no
matching capability object: the client reports the documented Cloud contract,
with capability provenance `documented`, not `negotiated`. It must still preserve
real authorization failures and server limits.

Cloud database URLs also accept POST `/warm` with an empty JSON object and a
credential that can read the database. Cloud starts the database's container and
opens the database without running a query, and replies at once with
`{"state":"ready"|"starting"|"skipped"}` (`starting` uses status 202). `skipped`
means Cloud declined because another database is busy or was used in the last
five seconds; a warm request never replaces such a database. Local services have
no `/warm` route.

## Shared asynchronous interface

The new Node entry is `@romedb/node/client`. Importing it does not load the native
addon or create a worker. Native `@romedb/node` imports retain their current API.

```ts
const db = await connect({ url, token });
const snapshot = await db.read([{ sql: 'SELECT * FROM posts LIMIT 20' }]);
const write = db.prepareWrite([
  { sql: 'UPDATE posts:p1 SET title=$title', params: { $title: 'Edited' } },
], { ifSequence: snapshot.sequence });
const result = await db.submit(write);
await db.close();
```

`info()` refreshes details. `read(statements, options)` executes a fresh snapshot.
`prepareWrite(statements, options)` produces a serializable immutable request
before sending. `submit(request, options)` and `recover(request, options)` send
the exact saved body to the exact database URL. `writeAtomic` is the convenience
prepare-and-submit form and includes that request in every uncertain error.
`close()` stops new requests and cancels outstanding transport work.
When RomeDB Cloud refuses a request with `503` and a `query_queue_*` code, the
request was never dispatched. The client waits for `retry-after` (at most 2 s,
within the request timeout) and sends it once more; any other `503` is returned.

When the local service process stops cleanly, it finishes admitted requests and then
checkpoints its MVCC log into the database file, so the next open has nothing to
replay. A fenced service skips that checkpoint and keeps the log for recovery. While
the service runs, the engine checkpoints automatically when the log passes about
4 MB, so the log does not grow without bound between restarts.

A client can send many requests on one HTTP connection. The service closes a
connection that waits more than 5 seconds for its next request, and says so with
`keep-alive: timeout=5`. An error reply, and every reply while half of the 64
connection places are taken, closes its connection.

Each statement has SQL and an optional typed `params` map. Accept 1–32 statements.
Each SQL field contains one statement; the backend validates it with the RomeQL
parser. The Studio editor uses the parser to produce the statement list. There
are no open transactions spanning HTTP requests. Do not rename the existing
non-atomic `executeBatch` operation or give it implicit atomic behavior.

The native-only entry `@romedb/node/embedded-client` exports
`openEmbedded({ path })` and the same client types. It implements the new methods
with one operation on one native worker connection per batch. Writes run on one worker.
Writes that wait while another request runs can share one durable commit. Each keeps its
own outcome, limits and sequence number, and none is answered before that commit.

Reads run at the same time on up to four workers: the one that writes and at most three
that only read. `info()` reports this as `activeRequests: 4`. A read worker starts when a
read would have to wait, and stops after 30 to 40 seconds without a read, so a caller that
sends one request at a time uses only the first worker. The rules for reads are:

- `sequence` is the last write in the snapshot of the read. No commit is published while
  a snapshot starts, so the two always match.
- A read contains every write that was sent before it on the same open file, awaited or
  not. It waits until each of those writes has succeeded or failed, and then gives its own
  result. A write that is sent after a read does not hold up that read.
- A read contains every write up to its `afterSequence`.
- A schema change waits for the running reads, and later reads wait for it. So does one
  write when the MVCC log has reached 16 MiB, because the engine can merge the log only
  while no read runs. The timeout of the waiting write does not end this wait, so one
  very long read can delay it.
- After a commit that was not confirmed, every worker refuses new requests.
- While a table made with `CREATE TABLE temp.name` exists, all reads run on the worker
  that writes, because only its connection has that table.
- All workers use the one open database of the process, so the file has one owner.

The adapter enforces the same value/row limits
and rejects user transaction control inside managed operations. It requires no
token or service. Embedded recovery is scoped to that adapter and its lifetime;
cross-process durable replay belongs to the service and Cloud.

Opening requires an existing file unless `create: true` explicitly creates one.
Local service request connections also enable SQL foreign keys before beginning
their transaction and report `foreignKeys: true` in capabilities. Cloud query
connections also enable foreign keys before BEGIN; immediate/deferred rollback
and the hosted common fixture pass qualification.
The adapter opens only MVCC files (`create: true` makes one) and refuses WAL files
with `RDB_UNSUPPORTED` before writing to them. It enables foreign keys on its managed
connection. `maxOpen` bounds the different files open in one process (default 16),
and closing the last client checkpoints the MVCC log. Clients for the same canonical file in one Node module share its workers
and revision. Other native handles do not advance that revision. Capabilities
state `sequenceScope: 'adapter'` and `replayDurability: 'adapter-lifetime'`.
The last client's close ends the replay lifetime. Reopening creates a new
identity and rejects old prepared requests before executing SQL.

## Database files

A database can be copied into a new `.romedb` file while it stays open. The copy
is one snapshot: it holds every write up to a sequence and none after it. Reads,
writes and schema changes continue while it is built. The file is a complete MVCC
database. `openEmbedded` and `romedb serve FILE` open it with no `-wal` or
`.db-log` file beside it. It keeps the database's ID, sequence and recent receipts.

| Where | Call | Result |
| --- | --- | --- |
| `romedb serve DATABASE` | `GET /v1/database/file` | 200 with the file as the body |
| `romedb serve --directory` | `GET .../databases/{id}/file` | the same, for one database |
| Cloud | `POST .../databases/{db}/file-exports`, then `GET .../file-exports/{id}/file` | A job builds the file; 200 with the file as the body once it is `ready` |
| Node, URL client | `db.exportFile({ signal, timeoutMs, waitMs })` | `{ sequence, size, body }` |
| Node, `openEmbedded` | `db.exportFile(destination, { signal, timeoutMs })` | `{ sequence, bytes }` |
| Node, `openEmbedded` | `db.exportFile({ signal, timeoutMs })` | `{ sequence, size, body }` |
| Node, `AsyncDatabase` | `db.exportFile(destination, { signal, timeoutMs })` | `{ bytes }` |
| Rust | `Database::start_file_export(destination, token)`, then `finish()` | `FileExport { file, bytes }` |

`body` is a `ReadableStream<Uint8Array>` and uses Web APIs only, so the URL client
also downloads files in Workers and browsers. It fails unless exactly `size` bytes
arrive. Read it to the end or cancel it.

The reply to `GET .../file` has these headers: `content-type:
application/vnd.romedb.database`, `content-length`, `x-romedb-sequence` (the
sequence of the copy), `x-romedb-database-id` and `cache-control: no-store`. It
needs the same token as the other routes. A `X-RomeDB-Database-ID` request header
is checked as for reads and writes. The service leaves this connection open for the
client to end. Node's `fetch` crashes the process if a socket closes while its reader
is paused. Errors use the service body
`{"error": {"code", "message"}}`, also on directory routes. One copy of a database
is built at a time; a second request gets 503 `RDB_BUSY` and can be retried.

A copy can leave data out:

| Node option | Query | Effect |
| --- | --- | --- |
| `emptyTables: ['a', 'b']` | `?empty=a,b` | The tables keep their schema and indexes but no rows, and the copy gets a new identity |
| `newIdentity: true` | `?identity=new` | Every row is kept. The copy has no database ID, sequence or receipts |

Names in `?empty=` are percent-encoded, and a name cannot hold a comma. A name that
is not a table gets 400 `RDB_VALIDATION`. So does an edge table's endpoint unless the
edge table is emptied too. Internal tables and views cannot be named. The query is at
most 4,096 bytes.

The rows of an emptied table are never read. The copy skips the table, every table
that holds its index data and the receipts, then builds its indexes again over no
rows. The rows cannot reach freed pages, a log or a receipt. With change capture on,
the `turso_cdc` table is left empty too. A table of your own that copies rows is not
found this way, so name it as well. A migration script is kept as it is, so a value
written in a script stays in the migration history. `sqlite_sequence` and
`sqlite_stat1` keep their numbers.

A copy with a new identity gets its ID the first time a service opens it, and its
sequence starts at 0. `x-romedb-sequence` is still the source database's sequence at
the snapshot, and `x-romedb-database-id` is still the source's ID. `serve --directory`
accepts such a file under any `{id}.romedb` name.

How a copy is made:

- The engine's `VACUUM INTO` runs on a separate connection, inside one read
  transaction. Commits wait only until that transaction has started; the reported
  sequence is read at that moment. On `openEmbedded`, writes run on one worker
  thread, which waits the same way.
- The copy is built in a new folder with mode 0700. For `GET .../file` and the
  streaming `exportFile`, the folder is beside the database file. The finished copy
  is opened and its name is removed before it is sent, so a stopped download leaves
  nothing behind. That disk needs room for one more copy of the database while it
  is built and sent.
- `exportFile(destination)` refuses a destination that exists, or whose `-wal`,
  `-shm`, `-log`, `-journal` or `.db-log` file exists, with `RDB_ALREADY_EXISTS`.
  It builds the copy in a folder beside the destination, then links the finished
  file into place with mode 0600, so the destination never holds a partial file.
- Checkpoints wait while a copy is built, so the MVCC log grows during a long
  export. The first checkpoint after the export merges it.
- `signal`, `timeoutMs` and closing the database cancel the copy and remove its
  folder. An embedded export settles with `RDB_CANCELLED`, or with the file if the
  copy finished first. For the URL client, `timeoutMs` (default: the client's
  timeout) covers building the copy, until the file starts arriving; `signal`
  also stops the download.
- Only MVCC databases are copied. A WAL file gets `RDB_UNSUPPORTED`.
- An `openEmbedded` sequence counts writes through that adapter and starts at 0 on
  each open. A file that only `openEmbedded` has written has no service sequence,
  so `romedb serve FILE` starts it at 0.
- The copy keeps the database's ID. `serve --directory` refuses it under another
  file name (409, a copied database); serve it alone or under its own ID.
- On Cloud, `exportFile` runs as a job (see the table above), and a Cloud import
  takes a `.romedb` file as well as a SQLite file.

## Values and results

Use the existing document-transfer-v1 tagged value encoding. User objects that
contain `type` or `value` fields remain ordinary objects inside an `Object` tag.

| Logical value | Wire value |
| --- | --- |
| Null | `{"type":"Null"}` |
| Boolean/string | Their named tag with the JSON scalar in `value` |
| Signed int64 | `{"type":"Integer","value":"9223372036854775807"}` |
| Finite float64 | `{"type":"Number","value":"3ff0000000000000"}` |
| Record | `{"type":"Record","value":{"table":"posts","key":{"type":"String","value":"p1"}}}` |
| Binary/vector | Their named tag with encoded byte integers in `value` |
| Array/object | Their named tag with recursively tagged contents in `value` |

Integer strings are canonical decimal int64; Number strings are 16 lowercase
hexadecimal IEEE-754 bits, preserving negative zero. The new client represents
Number results as explicit `Float64` values so integral floats retain their type
when edited and rebound. `bigint` represents Integer; strings never become records
implicitly. `Record` and `Vector` are explicit client types. Byte buffers are
copied on construction. Remote vectors can use encoded bytes without loading the
native addon; dense float32/float64 and sparse-entry constructors are also pure JS.
The backend remains responsible for validating the complete vector representation.

Object field absence means missing. Null is an explicit present value. Reject
`undefined`, array holes, non-finite numbers, out-of-range integers, unsupported
objects and nesting deeper than 64. Editing a document must not stringify typed
values into strings. Float64 values must be explicitly unwrapped for calculations.

Results contain `columns: string[]`, positional `rows: Value[][]`, and decimal
uint64 `affected` (decoded to bigint). Preserve duplicate column names and require
row width to match column count. Do not convert rows into keyed objects.

## Reads, writes and sequence conditions

Fresh read request:

```json
{"readVersion":2,"requestId":"example_read","afterSequence":12,"statements":[{"sql":"SELECT title FROM posts WHERE id=$id LIMIT 1","params":{"$id":{"type":"Record","value":{"table":"posts","key":{"type":"String","value":"p1"}}}}}]}
```

Read reply:

```json
{"readVersion":2,"requestId":"example_read","sequence":12,"results":[{"columns":["title"],"rows":[[{"type":"String","value":"Original"}]],"affected":"0"}]}
```

Every `/read` invocation uses a fresh, read-only transaction. Retrying may observe
newer data. `afterSequence` is a causal lower bound, not a historical snapshot.
Reject writes, transaction control and `ifSequence` before executing any statement.
Read success requires the matching request ID, readVersion 2 and sequence at least
the requested lower bound. Reads never advance the publication sequence.

Atomic write request:

```json
{"requestId":"example_write","afterSequence":12,"ifSequence":12,"statements":[{"sql":"UPDATE posts:p1 SET title=$title","params":{"$title":{"type":"String","value":"Edited"}}}]}
```

`/query` executes all statements atomically, including conversion and result-budget
checks. Reject user BEGIN/COMMIT/ROLLBACK, host-file operations, extensions, triggers
and arbitrary PRAGMA. `ifSequence` compares the current publication sequence
atomically with the mutation. A stale edit fails without changing the database.
This conservative condition can reject an edit after an unrelated write too.

Each published write request increments the sequence once. A SELECT sent through
`/query` also gets a receipt and advances the sequence. Accept only safe-integer
sequences below `Number.MAX_SAFE_INTEGER` for requests. A confirmed write reply has
the matching ID and a sequence strictly above `afterSequence`, at most 64 positions
ahead. Remember the maximum confirmed sequence; out-of-order responses cannot move
the client backwards.

Two write requests that change the same row at the same time both commit, one after
the other: the second waits for the first and then runs on its result. It waits for at
most five seconds, and only then answers `RDB_WRITE_CONFLICT`. While it waits it holds
its place among the running requests, and nothing is published for it.

## Durable replay and unknown outcomes

Retain the latest 64 published request receipts. Store the exact request identity,
request-body hash, outcome and result with the committed mutation. Local replay
metadata belongs in protected RomeDB storage and is committed atomically with the
write; a separate sidecar receipt cannot establish that invariant.

Replay an identical request before checking its optional sequence condition.
Changed-body reuse of a retained ID is a conflict. A previously unrecorded request
can execute only when `0 <= current - afterSequence < 64`; a request ahead of the
database also fails. This rule prevents an evicted request from executing again.
Database ID, sequence and receipts survive a service restart.

Save the request before dispatch if recovery across a client restart is required.
The journal contains version, canonical database URL and exact JSON body, never a
token. Write it exclusively with mode 0600, flush its contents and directory, and
refuse overwriting an existing journal. A journal is still private: it contains SQL
and parameter values. Load it with finite size/depth and envelope validation.

After dispatch, a timeout, cancellation, connection loss, malformed response or
HTTP rejection without a valid receipt leaves a write outcome `unknown`. Keep the
same ID, sequence bounds and exact body. Do not generate a replacement automatically.
A rejected recovery attempt does not prove that an earlier attempt rolled back.
If the receipt window expires, require reconciliation before making a new write.

Local and Cloud confirmed failures include ID, publication sequence and a typed
error receipt after all SQL effects are rolled back. Cloud retains zero-work stale
rejections and converts historical error strings at the confirmed public boundary
without rewriting stored receipts. Generic HTTP/network errors still leave a
write unresolved; a client cannot manufacture receipt identity or rollback.

## Finite budgets and errors

| Budget | Version-1 local default | Existing Cloud contract |
| --- | --- | --- |
| Request JSON | 8 MiB (64 KiB before the source after 0.2.22) | 1 MiB |
| Statements | 1–256 (1–32 before) | 1–32 |
| SQL text per statement | 64 KiB; send data as parameters | 1 MiB |
| Rows per result | 10,000 (1,000 before) | 1,000 |
| Aggregate result JSON | 8 MiB (256 KiB before) | 256 KiB |
| Client response envelope | 16 MiB (512 KiB before) | 512 KiB client bound; includes metrics and envelope |
| Active requests | 4 slots; a request over 1 MiB takes one slot per started MiB, up to 4 | Bounded native admission; hosted admission also applies |
| Waiting requests | 32 slots, counted the same way, served in arrival order | Hosted admission/quotas can reject |
| Request bodies in memory | 64 MiB across all HTTP connections; a body that does not fit gets `RDB_BUSY` | Hosted transport limits apply |
| Database connections | 5: four admitted requests plus the publication connection | Hosted owner manages its connections |
| HTTP connections | 64, with at most 36 database jobs | Hosted admission/quotas also apply |
| Header/body read deadline | 5 seconds per phase | Hosted transport limits also apply |
| Execution deadline | 15 seconds, or 1 to 600 with `romedb serve --timeout`; cooperative engine cancellation | 15-second native process limit |
| Client request timeout | 20 seconds, maximum configurable 600 seconds | Same client default |
| Receipt retention | 64 positions | 64 positions |
| Checked row reads per request | No fixed limit (1,000,000 in 0.2.36 and earlier) | 1,000,000 |
| Checked row mutations per request | No fixed limit (100,000 in 0.2.36 and earlier) | 100,000 |
| Checked VM steps per request | No fixed limit (10,000,000 in 0.2.36 and earlier) | 10,000,000 |
| Frontend write buffer | 10,000 rows and 64 MiB per buffer | Existing hosted budgets also apply |

The service reports the first five budgets in its details, under `limits`, as
`maxRequestBytes`, `maxStatements`, `maxRows`, `maxResultBytes` and
`maxResponseBytes`, next to `activeRequests` and `queuedRequests`. Clients enforce the
reported values and fall back to the earlier ones (64 KiB, 32, 1,000, 256 KiB and
512 KiB) for a server that reports none. RomeDB Cloud also reports `maxCommitBytes` and
`maxCommitRows`, the log one write may add and the rows it may change (1 MiB and
100,000, or 256 MiB and 5,000,000 with big commits); a local service reports neither,
and clients expose them without checking them before sending.

A client states the result limits it accepts in the `x-romedb-result-limits` header of
each read and write, as `rows=<n>; bytes=<n>`. The service uses the smaller of those and
its own limits for rows per statement and for the aggregate result JSON. A request
without the header keeps 1,000 rows and 256 KiB, so an older client never gets a result
it would refuse. A malformed header is refused with `RDB_VALIDATION`. Cloud reads the
same header.

A write receipt keeps its whole response, so a write that returns many rows also keeps
them in the database until 64 later writes replace its receipt.

Reads and writes accept optional `workLimits` with nonnegative safe-integer
`rowsRead`, `rowMutations` and `vmSteps`. On RomeDB Cloud these limits may reduce the
defaults, never raise or disable them. A local service and an embedded database are run
by their owner, so they have no defaults: only the limits in the request apply, and the
deadline and cancellation stop everything else. Their details report no `rowsRead`,
`rowMutations` or `vmSteps`. Zero is a valid budget. Include them in the exact
saved write body; changing a budget changes its recovery identity.

Client timeout includes connection setup and response reading. Finite server budgets
include queue time. A schema change waits only for the reads and writes already running:
once it waits, later reads and writes wait for it, so a steady stream of writes cannot
hold a migration off until its deadline. Cooperative deadlines are not process-memory caps. Service
qualification must measure memory and residual uncancellable work before release.
Native work counters bound rows read, mutations and VM steps; negotiated capabilities
must state which statements have checked coverage. No SQL prefix alone proves a
request read-only. Execution details remain engine-enforced.

Client errors have a stable `RDB_*` code and outcome: `not-sent`, `read-failed`,
`unknown`, or `rolled-back`. Only a valid receipt proves the last outcome. Keep
the request journal on unknown errors, plus HTTP status where available. Do not
include tokens, full request bodies or transport errors containing credential
headers in error messages. Authentication/capacity errors remain distinguishable.

## Compatibility and qualification

| Operation | Embedded adapter | Local service | Existing Cloud |
| --- | --- | --- | --- |
| Typed positional results | New client contract | Version 1 | Tagged response version 2 |
| Fresh read-only batch | One managed transaction | `/read`, version 2 | `/read`, version 2 |
| Atomic parameterized batch | One managed worker operation | `/query` | `/query` |
| Durable cross-process replay | Not advertised | Protected in-file receipts | Hosted retained receipts |
| Exact stale-edit condition | Adapter-scoped revision | `ifSequence` | `ifSequence` |
| INFO DB/TABLE/INDEX, EXPLAIN | Checked native APIs | Checked native APIs | Hosted metadata and indexed scalar EXPLAIN qualified |
| Vector/spatial/full-text | Existing checked native features | Same checked frontend | Existing checked runtime; budgets may reject |
| Capability discovery | Adapter reports limits | Negotiated details | Documented contract, no negotiated details |
| Auth/account administration | Not applicable | One protected service token | Outside shared client and Studio release |

Cloud imposes additional scopes, quotas, storage and admission limits. Changing
URL/token does not transfer data or remove those limits. Real Cloud qualification
requires an isolated database, dedicated credentials and recorded public API
evidence. The hosted common SDK fixture and production Studio browser workflow
pass, including typed edits, rejected drafts, rollback and exact uncertain-write
recovery; their dedicated fixtures were cleaned up. Mocked transport tests
establish client behavior only. Vector EXPLAIN remains explicitly unsupported,
and reserved automatic unique-index details remain an engine metadata limitation.

References: [current Cloud API](../../../cloud/docs/api.md),
[database JWTs](../../../cloud/docs/database-jwt.md),
[embedded deployment](deployment.md) and [transfer values](transfer.md).
