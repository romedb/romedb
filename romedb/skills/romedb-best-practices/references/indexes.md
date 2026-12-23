# Indexes

```romeql
INSERT INTO people:linh {name: 'Linh', email: 'linh@example.com', address: {city: 'Hanoi'}, tags: ['a'], team: [{role: 'lead'}]};

CREATE INDEX people_city_name ON people(address.city, name);
CREATE UNIQUE INDEX people_email ON people(email);
CREATE SEARCH INDEX people_tags ON people(tags) USING ARRAY;
CREATE SEARCH INDEX people_roles ON people(team.*.role) USING ARRAY;

SELECT name FROM people WHERE array::contains(tags, 'a');
SELECT p.name FROM people p WHERE array::contains(p.team.*.role, 'lead');
EXPLAIN QUERY PLAN SELECT p.name FROM people p WHERE p.address.city = 'Hanoi';
```

- The path in an index has no alias. The path in a query needs one.
- The collection must exist. Make an empty one with `CREATE TABLE people;`.
- An index on several fields helps from the first field on: city, or city and name. Not name alone. Up to 16 fields.
- `array::contains` needs an `ARRAY` index to be fast. An indexed array holds up to 4,096 elements.
- Index the field of a link (`posts.author`) when you look up by it.
- An indexed path cannot go through a link. Index the field in the linked collection, or store the value in the document.
- `EXPLAIN QUERY PLAN`: `SEARCH` with an index name is a direct lookup, `SCAN` reads everything. A scan is fine for a small collection.
- `DROP INDEX name` and `REINDEX name` work as in SQLite.

## Large collections in Cloud

`CREATE INDEX` in a query is for up to about 50,000 documents. For more, build it as a job. Reads go on while it runs:

```js
await db.buildIndex('CREATE INDEX posts_author ON posts(author)');
```

Full-text, vector and spatial indexes are in [search.md](search.md).
