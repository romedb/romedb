---
name: migrate-from-sqlite
description: Move a project from SQLite to RomeDB. Checks and imports the database file, then changes the code that used it. Give the path of the SQLite file.
disable-model-invocation: true
argument-hint: "[path of the SQLite file]"
---

# Migrate from SQLite

Move the project of the user from a SQLite file to RomeDB. Follow the `romedb-best-practices` skill too, if it is installed. The SQLite file is never changed. Do not delete it at the end.

## 1. Check the file

You need the [`romedb` command](https://romedb.com/docs/installation), on Linux, macOS (Apple silicon) or Windows.

```sh
romedb sqlite check app.sqlite
```

| In the file | Imported |
| --- | --- |
| Tables, indexes, views, triggers, `STRICT`, `AUTOINCREMENT`, foreign keys | Yes |
| `WITHOUT ROWID` tables, generated columns, UTF-16 text, `auto_vacuum` | No |
| FTS5, R-tree and other virtual tables | No |

If the check refuses the file, tell the user exactly what it found, and stop before you change code. Do not leave a table out silently. Usual answers, on a **copy** of the SQLite file and only when the user agrees:

- **An FTS5 table:** first find out where its text is. Read the definition and the triggers with `SELECT type, name, sql FROM sqlite_schema`.
  - `content='notes'`: the text is in the table `notes`.
  - No `content` option: the FTS5 table itself holds the text. **Copy it to an ordinary table before you drop it:** `CREATE TABLE notes_text AS SELECT rowid AS id, title, body FROM notes_fts;`
  - `content=''`: the text cannot be read back. Get it from where it came from.

  Then drop the triggers that write to the FTS5 table, and the table. After the import, move the text to a collection (step 5) and add a full-text index.
- **A generated column or `WITHOUT ROWID`:** make the table again without it, copy the rows, and calculate the value in the query.
- **`auto_vacuum`:** run `PRAGMA auto_vacuum = NONE; VACUUM;`.

## 2. Import

```sh
romedb sqlite import app.sqlite app.romedb
```

This makes a new file from one consistent moment. Then count the rows of every table in both files and compare. Report the numbers.

If the app writes to SQLite while you work, the import misses what comes later. Plan a short stop for the last import, and tell the user.

For RomeDB Cloud, use `romedb cloud import` or the dashboard. Triggers and `PRAGMA` do not run in Cloud.

## 3. Find the code

Search for the SQLite library: `better-sqlite3`, `node:sqlite`, `sqlite3`, `libsql`, `bun:sqlite`, or an ORM such as Drizzle, Prisma or Knex. RomeDB has no driver for these ORMs. If the project uses one, say so and ask before you go on, because every query must change.

## 4. Change the code

The tables stay tables and most SQL stays the same. What changes is how you call it:

| `better-sqlite3` | `AsyncDatabase` of `@romedb/node` |
| --- | --- |
| `new Database('app.sqlite')` | `await AsyncDatabase.open('app.romedb')` |
| `db.prepare(sql).all(a, b)` | `await db.all(sql, { $a: a, $b: b })` |
| `db.prepare(sql).get(a)` | `await db.first(sql, { $a: a })` |
| `db.prepare(sql).run(a)` | `await db.execute(sql, { $a: a })` |
| A row is an object | A row is an array, in the order of the columns |
| An integer is a `number` | An integer is a `bigint` |

- Name the columns. Do not depend on `SELECT *` with rows that are arrays.
- Change each `?` to a name such as `$id`, and pass an object with the `$` in the keys.
- Convert each `bigint` before JSON, and before arithmetic with numbers.
- `AsyncDatabase` does not turn on foreign keys. Run `PRAGMA foreign_keys = ON` after you open it. `openEmbedded` does this itself.
- For several statements in one transaction, use `openEmbedded` from `@romedb/node/embedded-client` and `writeAtomic([...])`.
- Remove other `PRAGMA` lines, such as `journal_mode`.
- One process at a time can open the file. If a worker, a script or a second server opened the SQLite file too, let all of them use `romedb serve` and `@romedb/client`.

## 5. Documents, only if the user wants them

Imported tables do not become documents. To change one, insert from a query:

```romeql
CREATE TABLE old_people(id INTEGER PRIMARY KEY, name TEXT, city TEXT);
INSERT INTO old_people VALUES (1, 'Linh', 'Hanoi'), (2, 'Minh', 'Hue');

CREATE TABLE people;
INSERT INTO people(id, name, city)
SELECT type::record('people', id), name, city FROM old_people;

SELECT id, name FROM people ORDER BY name;
```

Search indexes, field rules and links work on documents, not on tables.

## 6. Check and report

Run the tests of the project. Then say what was imported with the row counts, what was refused, which files changed, and what is left: the last import, the old dependency, and the SQLite file, which stays as a backup.
