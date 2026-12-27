# Clients

| Where the code runs | Package |
| --- | --- |
| Workers, Vercel, a browser backend, anywhere without a lasting disk | `@romedb/client`, over HTTP to RomeDB Cloud or `romedb serve` |
| A computer or server with a disk, Node.js 22 or later, on Linux (glibc), macOS (Apple silicon) or Windows x64 | `@romedb/node`, which opens a file. Install with optional dependencies: they hold the engine for the system |
| Python 3.10 or later, Linux x64 | The wheel in the release archive. It is not on PyPI |

Keep a token on the server. Never put it in browser code or in a variable that starts with `NEXT_PUBLIC_`.

## HTTP

```js
import { connect } from '@romedb/client';

const db = await connect({ url: process.env.ROMEDB_URL, token: process.env.ROMEDB_TOKEN });

const { results } = await db.read([
  { sql: 'SELECT id, title FROM posts WHERE status = $status LIMIT 20', params: { $status: 'published' } },
  { sql: 'SELECT count(*) FROM posts' },
]);
const [posts, total] = results;

await db.writeAtomic([
  { sql: 'UPDATE accounts SET balance = balance - $n WHERE id = $from', params: { $n: 30, $from: 'linh' } },
  { sql: 'UPDATE accounts SET balance = balance + $n WHERE id = $to', params: { $n: 30, $to: 'minh' } },
]);
```

`read` cannot change anything, and all its queries see one moment. `writeAtomic` commits everything or nothing. Up to 256 statements in one call. A call stops after 20 seconds unless you pass `{ timeoutMs }`.

Both return `results`, one for each statement, with `columns`, `rows` and `affected` (the changed rows, a `bigint`). An `UPDATE` that matches nothing is not an error, so look at `affected` or at the rows of `RETURNING`:

```js
const { results: [change] } = await db.writeAtomic([
  { sql: 'UPDATE posts SET status = $s WHERE id = $id', params: { $s: 'published', $id: new Record('posts', key) } },
]);
if (change.affected === 0n) throw new Error('This post does not exist');
```

When one statement must stop the others, let the database refuse it. With `CHECK(balance >= 0)` on the table, a transfer that takes too much fails with `RDB_CONSTRAINT`, and nothing of the batch stays.

- **Workers:** `connect` for each request is fine, since it does not wait for the network. Put the URL in `vars` of `wrangler.jsonc` and the token in a secret: `npx wrangler secret put ROMEDB_TOKEN`. No `nodejs_compat` flag is needed.
- **Next.js:** put `connect` in one file with `import 'server-only'`. There is no pool to manage.
- **Development:** `romedb serve app.romedb --create` gives `http://127.0.0.1:4321/v1/database` and writes the token to `app.romedb.token`. Keep that file out of git.
- **A server that stays on:** `romedb serve app.romedb --daemon` makes a systemd service on Linux. It starts with the computer. `--remove-daemon` removes it. Ask the user before you run either.
- **Long calls:** `romedb serve` stops a call after 15 seconds. For an index on a large table, start it with `--timeout 600` and pass `{ timeoutMs: 600_000 }` to the call. A database that you run yourself has no limit on the rows that a call reads or changes.

## Embedded

`openEmbedded` has the same methods as `connect`, so moving to Cloud later changes one line:

```js
import { existsSync } from 'node:fs';
import { openEmbedded, Record } from '@romedb/node/embedded-client';

const path = 'app.romedb';
const db = await openEmbedded({ path, create: !existsSync(path) });
```

`create: true` fails if the file exists. Open the file once when the server starts, share `db`, and call `await db.close()` at the end. Up to four reads run at once, and a read contains every write sent before it. Do not call `last_insert_rowid()` or `changes()` in a separate `read`: use `RETURNING` in the write.

`AsyncDatabase` from `@romedb/node` has one call for each statement: `execute`, `all`, `first`, `exactlyOne`, and `migrate`. `openEmbedded` has no `migrate`: run `romedb --migrate`, or open the file with `AsyncDatabase` once at the start, migrate and close it.

`Database` is the same as `AsyncDatabase` but blocks: use it in scripts, not in a server.

In Next.js, add `serverExternalPackages: ['@romedb/node']` to the configuration.

## Values

| RomeDB | `@romedb/node` | `@romedb/client`, `openEmbedded` |
| --- | --- | --- |
| Integer | `bigint` | `bigint` |
| Number with a fraction | `number` | `Float64`, number in `.value` |
| Record ID | `Record` | `Record` |
| Vector | `Vector` | `Vector` |
| Binary | `Buffer` | `Uint8Array` |

Import `Record`, `Float64` and `Vector` from the package that you opened the database with. A whole JavaScript number such as `5` is stored as an integer. For a float, write `new Float64(5)`.

To send rows as JSON:

```js
const plain = (key, value) => {
  if (typeof value === 'bigint') return Number(value); // String(value) above 2^53
  if (value instanceof Float64) return value.value;
  if (value instanceof Record) return String(value);
  return value;
};
const objects = results[0].rows.map(row => Object.fromEntries(results[0].columns.map((name, i) => [name, row[i]])));
return new Response(JSON.stringify(objects, plain), { headers: { 'content-type': 'application/json' } });
```

An ID that came from a URL is text. Make it a record before you bind it: `new Record('posts', key)`.
