# Search

Every search function is used in `FROM`, and returns the `id` of each match with a score or a distance. Join back to the collection to read fields. Index names are strings.

## Words

```romeql
INSERT INTO posts:lake {title: 'Balconies over the lake', body: 'Slow coffee with a view.', locale: 'en'};
INSERT INTO posts:soup {title: 'Noodle soup at dawn', body: 'Where the city has breakfast.', locale: 'en'};

CREATE SEARCH INDEX posts_text ON posts(title, body) USING FULLTEXT
WITH (stemmer = 'english', fold = true, weights = 'title=3', filters = 'locale');

SELECT p.title, hit.score
FROM search::text('posts_text', 'balcony coffee', 20) hit
JOIN posts p ON p.id = hit.id
ORDER BY hit.score DESC;

SELECT count FROM search::count('posts_text', 'coffee', 1000);

SELECT search::snippet('posts_text', p.body, 'coffee', 80) AS snippet
FROM search::text('posts_text', 'coffee', 10) hit
JOIN posts p ON p.id = hit.id;
```

A higher score is better. The third argument is the most results you want.

**Filter inside the search.** Name up to 4 fields in `filters` when you make the index, then pass an object as the fifth argument:

```js
const { results } = await db.read([{
  sql: `SELECT p.title, hit.score
        FROM search::text('posts_text', $q, 20, NULL, $filter) hit
        JOIN posts p ON p.id = hit.id
        ORDER BY hit.score DESC`,
  params: { $q: 'coffee', $filter: { locale: 'en' } },
}]);
```

Query words: `tea lake` finds either, `+tea +lake` both, `-milk` leaves out, `"egg coffee"` a phrase, `cof*` a prefix, `cofee~1` one wrong letter. A query with a mistake fails with `RDB_VALIDATION`: an open quote, or only words with `-`. When a user typed it, catch that error, or keep only the letters and digits if you do not offer these forms. An empty query finds nothing.

`tokenizer = 'ngram'` matches parts of words. To change options, drop the index and make it again.

## Meaning

```romeql
INSERT INTO notes:tea {text: 'Green tea', embedding: vector32('[0.9, 0.1, 0.0]')};
INSERT INTO notes:rain {text: 'Rain in May', embedding: vector32('[0.0, 0.2, 0.9]')};

CREATE SEARCH INDEX notes_vec ON notes(embedding) USING VECTOR
WITH (dimensions = 3, metric = 'cosine');

SELECT n.text, hit.distance
FROM search::vector('notes_vec', vector32('[1, 0, 0]'), 5) hit
JOIN notes n ON n.id = hit.id
ORDER BY hit.distance;
```

A smaller distance is closer. RomeDB does not make embeddings: call the model in your code, and set `dimensions` to the size it returns (up to 4,096). Bind `Vector.float32(array)`, not text. Use the same model for the documents and the query.

A fourth argument limits the search to a list of IDs, up to 4,096: `array::new(notes:tea)`.

A fifth argument, since 0.2.49, is how many candidates the search looks at: 1 to 10,000, 512 without it. Fewer are faster and can miss more of the nearest records. Write `NULL` as the fourth argument to search all records: `search::vector('notes_vec', $v, 5, NULL, 128)`. Leave it out unless the search is too slow, and compare the results on the user's own data first.

## Places

```romeql
INSERT INTO places:egg {name: 'Egg & Bean', at: geo::point(105.8544, 21.0335)};
CREATE SEARCH INDEX places_at ON places(at) USING SPATIAL;

SELECT p.name, hit.distance_m
FROM search::near('places_at', geo::point(105.8520, 21.0320), 1000) hit
JOIN places p ON p.id = hit.id
ORDER BY hit.distance_m;

SELECT p.name, hit.distance_m
FROM search::nearest('places_at', geo::point(105.8520, 21.0320), 5) hit
JOIN places p ON p.id = hit.id
ORDER BY hit.distance_m;
```

`geo::point` takes the **longitude first**. `search::near` takes a distance in metres. `search::nearest` takes a number of results.

Areas are GeoJSON polygons. The first and the last point of a ring are the same:

```romeql
INSERT INTO zones:centre {name: 'Centre', area: {type: 'Polygon', coordinates: [[[105.84, 21.02], [105.86, 21.02], [105.86, 21.04], [105.84, 21.04], [105.84, 21.02]]]}};
CREATE SEARCH INDEX zones_area ON zones(area) USING SPATIAL WITH (geometry = 'region');
SELECT id FROM search::containing('zones_area', geo::point(105.8544, 21.0335), 'covers');
```
