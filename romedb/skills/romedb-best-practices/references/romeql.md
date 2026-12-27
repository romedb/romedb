# RomeQL statements

RomeQL is SQLite's SQL plus documents. `SELECT`, `JOIN`, `GROUP BY`, `WITH`, window functions and `ON CONFLICT` work as in SQLite.

## Insert

```romeql
INSERT INTO people:linh {name: 'Linh', city: 'Hanoi', address: {city: 'Hanoi', zip: '100000'}};
INSERT INTO people {name: 'Minh', city: 'Hue'};
UPSERT people:linh {role: 'editor'};
```

Without an ID, RomeDB makes a key that sorts by creation time. `INSERT` fails if the ID exists. `UPSERT` creates the record, or merges the fields into it.

Values from code go in as parameters, one for each field or one for the whole document:

```js
await db.writeAtomic([
  { sql: 'INSERT INTO comments {text: $text, post: $post}', params: { $text: text, $post: new Record('posts', postKey) } },
  { sql: 'INSERT INTO people DOCUMENT $person', params: { $person: { name: 'Sara', tags: ['new'] } } },
]);
```

## Select

```romeql
SELECT * FROM people:linh;
SELECT name, city FROM people WHERE city = 'Hanoi' ORDER BY name LIMIT 20;
SELECT * OMIT city FROM people;
SELECT p.name FROM people p WHERE p.address.city = 'Hanoi';
SELECT p.address.{city, zip} AS address FROM people p WHERE p.id = people:linh;
SELECT record::table(id) AS collection, record::id(id) AS key FROM people;
```

`SELECT *` gives one column, `document`. A nested path starts with an alias or with the collection name.

## Links

```romeql
INSERT INTO posts:one {title: 'One', author: people:linh, reviewers: [people:linh], tags: ['news', 'food'], jobs: [{title: 'Edit', on: true}]};

SELECT p.title, p.author.name FROM posts p;
SELECT p.title, p.author.{name, city} AS author FROM posts p;
SELECT p.title FROM posts p WHERE p.author.city = 'Hanoi' ORDER BY p.author.name;
SELECT title FROM posts WHERE author = people:linh;
SELECT * FROM posts ORDER BY title LIMIT 20 FETCH author, reviewers;
```

A path through a link works in every clause of a query, but it cannot use an index of the linked collection. To filter a large collection by a field of the linked record, write a `JOIN`. `CHECK`, computed fields and index keys stop at the link.

`FETCH` comes last and puts the whole linked document in place of the ID. Filters and sorting run before it. A link to a missing record gives null.

## Arrays

```romeql
SELECT title FROM posts WHERE array::contains(tags, 'food');
SELECT p.title, t.value AS tag FROM posts p CROSS JOIN array::unnest(p.tags) t ORDER BY t.key;
SELECT p.jobs.*.title AS titles, p.jobs[WHERE on = true].{title} AS now FROM posts p;
```

Also: `array::len`, `array::append`, `array::distinct`, `array::flatten`. In an expression, write a list as `array::new(1, 2)`. The form `[1, 2]` is for documents.

## Groups

```romeql
INSERT INTO reports {author: 'Linh', day: '2026-12-01', title: 'First'};
INSERT INTO reports {author: 'Linh', day: '2026-12-03', title: 'Second'};

SELECT author, max(day) AS last_day, title FROM reports GROUP BY author;
```

With one `max()` or `min()`, the other columns come from the row that has that value, so this gives the newest report of each author. Before 0.2.45 they came from another row. With both `max()` and `min()` in one query, use a window function.

## Update

| Form | The other fields |
| --- | --- |
| `SET a = 1` | Stay |
| `MERGE {...}` | Stay, also inside nested objects |
| `CONTENT {...}` | Are removed. The ID stays |
| `PATCH [...]` | Stay. Each step changes one place |
| `UNSET a` | Stay. The named field is removed |

```romeql
UPDATE people:linh MERGE {address: {zip: '110000'}};
UPDATE people:linh UNSET role;
UPDATE posts:one PATCH [{op: 'add', path: '/tags/-', value: 'new'}];
UPDATE people SET active = true WHERE city = 'Hue';
UPDATE people:linh MERGE {visits: 1} RETURNING *;
UPDATE people:linh MERGE {visits: 2} RETURNING doc::diff() AS changes;
```

`RETURNING` reads the result in the same step. Do not read the record again.

To fill a collection from a query, name the fields. Without `id`, RomeDB makes the keys:

```romeql
CREATE TABLE old_notes(id INTEGER PRIMARY KEY, body TEXT);
INSERT INTO old_notes VALUES (1, 'Tea');
CREATE TABLE notes;
INSERT INTO notes(id, body) SELECT type::record('notes', id), body FROM old_notes;
```

## Delete

```romeql
DELETE people:nobody;
DELETE FROM people WHERE active = true;
```

Deleting a record that does not exist is not an error. A link does not stop a delete: posts keep the ID of a deleted person.

## Other statements

`INFO FOR DB` lists what is in the database. `INFO FOR TABLE posts` shows fields, rules and indexes. Read these before you write a query for a database you do not know. `TIMEOUT 500ms` as the last clause stops a slow query.
