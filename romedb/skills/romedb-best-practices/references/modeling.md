# Modeling

## Collection or table

| Data | Use |
| --- | --- |
| Objects with nested or optional parts: posts, products, profiles | A collection |
| Rows with a fixed shape and foreign keys: orders, ledgers, events | An SQL table |
| One record belongs to another | A link: a record ID in a field |
| Many-to-many, data on the relationship, or several steps | An edge table, see [graph.md](graph.md) |

Both kinds live in one database, one query and one transaction. To join them, keep the record ID as text in the table:

```romeql
CREATE TABLE ratings(product_id TEXT NOT NULL, stars INTEGER NOT NULL);
INSERT INTO products:desk {name: 'Desk', price: 1250};
INSERT INTO ratings VALUES ('products:desk', 5), ('products:desk', 4);

SELECT p.name, avg(r.stars) AS stars
FROM products p JOIN ratings r ON r.product_id = p.id
GROUP BY p.name;
```

## Field rules

A collection takes any document until you add rules.

```romeql
CREATE TABLE articles;
DEFINE FIELD title ON articles TYPE string REQUIRED;
DEFINE FIELD price ON articles TYPE integer REQUIRED CHECK(price >= 0);
DEFINE FIELD status ON articles TYPE string DEFAULT 'draft';
DEFINE FIELD tags ON articles TYPE array<string>;
DEFINE FIELD author ON articles TYPE record<people>;
DEFINE FIELD slug ON articles TYPE string VALUE (lower(title));

INSERT INTO articles:one {title: 'One', price: 100};
SELECT status, slug FROM articles;
```

- Order of the parts: `TYPE`, `REQUIRED`, `NULLABLE`, `DEFAULT`, `READONLY`, `CHECK`.
- Types: `string`, `number`, `integer`, `boolean`, `object`, `array`, `binary`, `record`, `vector`, `any`, and forms such as `record<people>` and `vector<1536>`.
- `VALUE (...)` is calculated on each write and stored. It can use other fields of the same document.
- `DEFINE SCHEMA ON articles STRICT` refuses fields that are not defined.
- A write that breaks a rule fails with `RDB_VALIDATION`. A new rule is refused if a stored document breaks it.

## Values

- **Time:** there is no date type. Store milliseconds since 1970 as an integer, or ISO text such as `'2026-12-23T09:00:00Z'`. Do not mix them in one field.
- **Money:** the smallest unit, as an integer. `1250` is 12.50.
- **Missing and null** are different in a stored document. Both read as null in a query. `UNSET` removes a field.

## Records that link back

```romeql
INSERT INTO people:linh {name: 'Linh'};
INSERT INTO posts:one {title: 'One', author: people:linh};
CREATE INDEX posts_author ON posts(author);
DEFINE RELATION authored_posts ON people FROM posts.author;

SELECT p.name, relation::fetch(p.id, 'authored_posts', 20) AS posts
FROM people p WHERE p.id = people:linh;
```

## Migrations

Keep the schema in files with a number in front, such as `migrations/001_people.sql`, and apply them in order:

```sh
romedb --migrate ./migrations app.romedb
```

`Database` and `AsyncDatabase` have `db.migrate([{ version: 1n, name, sql }])`: give the whole list each time. Never edit a migration that ran. Add a new one.

Over HTTP there is no `migrate`. Send the statements of a migration with `writeAtomic`, and keep a record of the versions that ran.

## Foreign keys

`openEmbedded` turns them on. With `Database`, `AsyncDatabase` or the shell, run `PRAGMA foreign_keys = ON;` for each connection.
