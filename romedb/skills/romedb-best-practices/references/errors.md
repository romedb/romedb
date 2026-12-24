# Errors

Test `error.code`, not the message.

| Code | Do this |
| --- | --- |
| `RDB_SYNTAX` | Correct the statement |
| `RDB_PARAMETER` | Check the names. The key has the `$` |
| `RDB_VALIDATION` | A document breaks a field rule. Tell the user |
| `RDB_CONSTRAINT` | A unique index, foreign key or edge rule. Tell the user |
| `RDB_NOT_FOUND`, `RDB_ALREADY_EXISTS` | Check the name. Use `IF NOT EXISTS` |
| `RDB_UNSUPPORTED` | The statement is not available here. In Cloud: triggers, `PRAGMA`, `ATTACH`, `VACUUM` |
| `RDB_LIMIT` | Do less at once |
| `RDB_CANCELLED` | A time limit or signal stopped it. Nothing was saved |
| `RDB_BUSY`, `RDB_BUSY_SNAPSHOT`, `RDB_WRITE_CONFLICT` | Repeat the whole transaction |
| `RDB_ENGINE` | Read the message, for example "no such table" |

## Repeat a transaction

With `romedb serve`, a write waits up to 5 seconds for another write of the same row before it fails with `RDB_WRITE_CONFLICT`.

Read the data again inside the loop, because it has changed:

```js
const REPEAT = new Set(['RDB_BUSY', 'RDB_BUSY_SNAPSHOT', 'RDB_WRITE_CONFLICT']);

async function repeat(work, tries = 5) {
  for (let n = 1; ; n++) {
    try {
      return await work();
    } catch (error) {
      if (!REPEAT.has(error.code) || n === tries) throw error;
      await new Promise(done => setTimeout(done, 20 * 2 ** n * Math.random()));
    }
  }
}
```

Do not repeat other errors. They come back until something changes.

## When the answer is lost

Over HTTP, an error has an `outcome`: `not-sent` (send it again), `rolled-back` (nothing changed), `read-failed`, or `unknown` (the write may be saved). For `unknown`, ask for the result of the same write. Never send it as a new one:

```js
await db.info(); // once after you connect
const write = db.prepareWrite([{ sql: 'UPDATE posts:hello SET views = views + 1' }]);
try {
  await db.submit(write);
} catch (error) {
  if (error.outcome !== 'unknown') throw error;
  await db.recover(write); // applied once, not twice
}
```
