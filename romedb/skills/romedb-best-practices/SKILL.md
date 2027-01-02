---
name: romedb-best-practices
description: Rules for correct RomeDB code. Use when you write or review RomeQL, or code that uses @romedb/node, @romedb/client, the romedb command, romedb serve, RomeDB Cloud or a .romedb file. Covers record IDs, parameters, nested fields, links, search, value types, transactions and errors.
user-invocable: false
---

# RomeDB best practices

RomeDB is a database for documents, SQL tables, graphs and search. Its language, RomeQL, is SQLite's SQL plus documents. Most SQL knowledge applies. The rules below are where it does not.

Tested with RomeDB 0.2.51. Check the version with `SELECT romedb_version()`. The full documentation is at https://romedb.com/docs.

## Rules

1. **A record ID is a type, not a string.** Write `people:linh` in RomeQL, or bind `new Record('people', 'linh')`. The bound string `'people:linh'` stays a string and does not match an ID or a link.
2. **Bind every value.** Write `$name` in the statement and put the `$` in the key: `{ $name: value }`. Never build a statement from input. A parameter cannot name a table or a field: choose those from a fixed list in the code.
3. **Give a collection an alias to read nested fields.** `d.address.city` works. `address.city` fails, because SQL reads `address` as a table.
4. **`CREATE TABLE posts;` makes a collection of documents. With columns, it makes an SQL table.** The first document makes a collection too. The collection must exist before you add an index, a field rule or an edge table.
5. **`SELECT *` on a collection returns one column, `document`,** with the whole object. Name the fields when you want columns.
6. **Follow a link in the same query, with a plain path:** `p.author.name` gives the value, `p.author.{name, city}` gives an object. Start the path with the collection or its alias. Do not read the linked record with a second query. Before 0.2.37, `p.author.name` gives null: write `p.author.{name}.name`.
7. **`SET` and `MERGE` keep the other fields. `CONTENT` removes them.** `UPSERT` creates the record or merges into it.
8. **A search function returns IDs and scores.** Join back to the collection on `hit.id`. Filter inside the search. A `WHERE` outside runs after the search has chosen its results, so it can leave too few.
9. **Integers are `bigint` in JavaScript, and `JSON.stringify` refuses them.** With `@romedb/client` and `openEmbedded`, a number with a fraction is a `Float64`, with the number in `.value`. Convert before you send JSON.
10. **A row is an array,** in the order of the columns. It is not an object.
11. **Statements of one change go in one `writeAtomic`,** without `BEGIN` or `COMMIT`. Queries of one page go in one `read`. Do not make one call for each row with `Promise.all`: a client runs 32 calls at a time.
12. **Repeat a transaction only for `RDB_BUSY`, `RDB_BUSY_SNAPSHOT` and `RDB_WRITE_CONFLICT`,** and repeat all of it. When `error.outcome` is `'unknown'`, do not send the write again: use `recover`.
13. **Choose the client by the disk.** No lasting disk (Workers, Vercel, a browser): `@romedb/client`. A computer or server with a disk, on Linux, macOS (Apple silicon) or Windows: `@romedb/node`. Before 0.2.47, it runs on Linux x64 only. Never install `@romedb/node` for a Worker.
14. **One process at a time can open a file.** To share it, let every program use `romedb serve`.
15. **Check large queries with `EXPLAIN QUERY PLAN`.** `SEARCH` uses an index. `SCAN` reads the whole collection.

## A typical example

```romeql
INSERT INTO people:linh {name: 'Linh', address: {city: 'Hanoi'}};
INSERT INTO posts:tea {title: 'Tea', status: 'published', author: people:linh, created: 1796025600000};

SELECT p.title, p.author.name AS author
FROM posts p
WHERE p.status = 'published' AND p.author = people:linh
ORDER BY p.created DESC
LIMIT 10;
```

From code:

```js
import { connect, Float64, Record } from '@romedb/client';

const db = await connect({ url: process.env.ROMEDB_URL, token: process.env.ROMEDB_TOKEN });

const { results } = await db.read([{
  sql: `SELECT p.title, p.author.name AS author
        FROM posts p
        WHERE p.status = $status AND p.author = $author
        ORDER BY p.created DESC
        LIMIT 10`,
  params: { $status: 'published', $author: new Record('people', 'linh') },
}]);

const plain = (key, value) => {
  if (typeof value === 'bigint') return Number(value);
  if (value instanceof Float64) return value.value;
  if (value instanceof Record) return String(value);
  return value;
};
const json = JSON.stringify(results[0].rows, plain);
```

## References

Read the one that fits the task.

| Task | File |
| --- | --- |
| Write statements: insert, select, update, arrays, results of a write | [references/romeql.md](references/romeql.md) |
| Design collections, tables, links, field rules, migrations | [references/modeling.md](references/modeling.md) |
| Make a query fast | [references/indexes.md](references/indexes.md) |
| Full-text, vector and map search | [references/search.md](references/search.md) |
| Relationships over several steps | [references/graph.md](references/graph.md) |
| Connect from JavaScript, Python, Next.js or Workers, and convert values | [references/clients.md](references/clients.md) |
| Handle errors, retries and lost answers | [references/errors.md](references/errors.md) |
| RomeDB Cloud: tokens, branches, files, MCP, limits | [references/cloud.md](references/cloud.md) |
