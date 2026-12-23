---
name: add-search
description: Add full-text, vector or map search to a RomeDB collection, with the index, the query and a check. Give the collection and what to search, such as "posts by title and body".
disable-model-invocation: true
argument-hint: "[collection] by [fields]"
---

# Add search

Add search to a collection of the user. Follow the `romedb-best-practices` skill too, if it is installed.

## 1. Find out what to search

Take the collection and the fields from the request. Then look at the data: the migrations, the code that writes the collection, or `INFO FOR TABLE posts`. Ask only for what you cannot find.

| The user wants | Kind |
| --- | --- |
| Words, titles, names, a search box | Full-text |
| Similar meaning, "related", questions in plain language | Vector. It needs a model that makes embeddings |
| Near me, inside an area | Map |

Start with full-text when it is not clear. It needs no model and no keys.

The fields must be in a collection of documents. An SQL table has no search index.

## 2. Write the migration

Add a new migration file. Do not edit one that ran.

**Full-text.** Name the fields that narrow the search, such as language, owner or status, in `filters` (up to 4). Without that, they cannot be filtered inside the search.

```romeql
INSERT INTO posts:a {title: 'Coffee by the lake', body: 'Slow mornings.', locale: 'en'};

CREATE SEARCH INDEX posts_text ON posts(title, body) USING FULLTEXT
WITH (stemmer = 'english', fold = true, weights = 'title=3', filters = 'locale');

SELECT p.title, hit.score
FROM search::text('posts_text', 'coffee', 20) hit
JOIN posts p ON p.id = hit.id
ORDER BY hit.score DESC;
```

Set `stemmer` to the language of the text, and leave it out for mixed languages. `fold = true` ignores accents.

**Vector.** `dimensions` is the size that the model returns. Look it up, do not guess.

```romeql
INSERT INTO notes:tea {text: 'Green tea', embedding: vector32('[0.9, 0.1, 0.0]')};

CREATE SEARCH INDEX notes_vec ON notes(embedding) USING VECTOR
WITH (dimensions = 3, metric = 'cosine');
```

**Map.** `geo::point` takes the longitude first.

```romeql
INSERT INTO places:egg {name: 'Egg & Bean', at: geo::point(105.8544, 21.0335)};

CREATE SEARCH INDEX places_at ON places(at) USING SPATIAL;
```

An index is built from the documents that exist, and follows every write. In RomeDB Cloud, use `db.buildIndex(...)` for more than about 50,000 documents.

## 3. Write the query

Add one function where the project keeps its queries. Bind the words, never put them in the statement:

```js
export async function searchPosts(db, words, locale) {
  const { results } = await db.read([{
    sql: `SELECT p.id, p.title, search::snippet('posts_text', p.body, $q, 80) AS snippet
          FROM search::text('posts_text', $q, 20, NULL, $filter) hit
          JOIN posts p ON p.id = hit.id
          ORDER BY hit.score DESC`,
    params: { $q: words, $filter: { locale } },
  }]);
  return results[0].rows.map(([id, title, snippet]) => ({ id: String(id), title, snippet }));
}
```

- Put the filter in the fifth argument, not in a `WHERE` outside.
- Return early for empty input. A query with a mistake, such as an open quote, fails with `RDB_VALIDATION`: show "no results" or a hint, not a server error.
- `search::snippet` gives a list of `{text, match}` parts of plain text. Escape them as usual when you show them.
- For a vector search, make the embedding of the query with the same model as the documents, and bind `Vector.float32(...)`. Also write the embedding when a document is created or its text changes, and add a script for the documents that exist.
- For a map, use `search::near(index, point, metres)` or `search::nearest(index, point, count)`.

## 4. Check it

Run the migration on a copy or a development database. Search for a word that is in the data, one that is not, and one with a filter. Say what came back.

## 5. Report

Say which index and which function you added, how to apply the migration, and what the user must still do, such as a key for a model.
