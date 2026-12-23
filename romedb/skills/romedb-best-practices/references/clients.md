# Clients

| Where the code runs | Package |
| --- | --- |
| Workers, Vercel, a browser backend, macOS, Windows, anywhere without a lasting disk | `@romedb/client`, over HTTP to RomeDB Cloud or `romedb serve` |
| A server with a disk, Linux x64, Node.js 22 or later | `@romedb/node`, which opens a file |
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

- **Workers:** `connect` for each request is fine, since it does not wait for the network. Put the token in a secret, not in `vars`.
- **Next.js:** put `connect` in one file with `import 'server-only'`. There is no pool to manage.
- **Development:** `romedb serve app.romedb --create` gives `http://127.0.0.1:4321/v1/database` and writes the token to `app.romedb.token`. Keep that file out of git.

## Embedded

`openEmbedded` has the same methods as `connect`, so moving to Cloud later changes one line:

```js
import { existsSync } from 'node:fs';
import { openEmbedded, Record } from '@romedb/node/embedded-client';

const path = 'app.romedb';
const db = await openEmbedded({ path, create: !existsSync(path) });
```

`create: true` fails if the file exists. Open the file once when the server starts, share `db`, and call `await db.close()` at the end.

`AsyncDatabase` from `@romedb/node` has one call for each statement: `execute`, `all`, `first`, `exactlyOne`, and `migrate`. `Database` is the same but blocks: use it in scripts, not in a server.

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
