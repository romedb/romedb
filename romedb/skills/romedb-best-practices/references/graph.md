# Graph

Use a link for one author of a post. Use an edge table for followers, for data on the relationship, or for several steps.

```romeql
INSERT INTO people:linh {name: 'Linh', active: true};
INSERT INTO people:minh {name: 'Minh', active: true};
INSERT INTO people:sara {name: 'Sara', active: true};

CREATE EDGE TABLE follows FROM people TO people ON DELETE CASCADE;
CREATE UNIQUE INDEX follows_pair ON follows(source, target);

RELATE people:linh -> follows -> people:minh {since: '2026-10-12', weight: 3};
RELATE people:minh -> follows -> people:sara {since: '2026-11-02', weight: 1};
```

- The collections must exist first. An edge to a missing record is refused.
- `ON DELETE RESTRICT` is the default: it refuses to delete a node that has edges. `CASCADE` deletes the edges too.
- Two records can have many edges, unless a unique index on `source, target` allows one.

## Read

`GRAPH(...)` goes in `FROM`. Its columns are `root`, `node`, `edge` and `depth`, and `nodes` and `edges` for paths. Join `node` and `edge` by ID.

```romeql
SELECT p.name, e.since
FROM GRAPH(people:linh -> follows -> people) AS g
JOIN people p ON p.id = g.node
JOIN follows e ON e.id = g.edge;

SELECT g.node FROM GRAPH(people:minh <- follows <- people) AS g;

SELECT p.name, g.depth
FROM GRAPH(people:linh -> follows -> people DEPTH 1 TO 3 MODE REACHABLE) AS g
JOIN people p ON p.id = g.node
ORDER BY g.depth;

SELECT g.nodes FROM GRAPH(people:linh -> follows -> people DEPTH 1 TO 3 MODE PATHS) AS g;

SELECT g.node
FROM GRAPH(people:linh -> (follows AS f WHERE f.weight >= 2) -> (people AS p WHERE p.active = true)) AS g;
```

`MODE REACHABLE` gives each node once, with its shortest distance. `MODE PATHS` gives every path. Put a filter inside the arrows to stop following early. Use `<->` for both directions.

## Change

An edge is a document. Its two ends are fixed: to move an edge, delete it and make a new one.

```romeql
UPDATE follows MERGE {weight: 5} WHERE source = people:linh AND target = people:minh;
DELETE FROM follows WHERE source = people:linh AND target = people:minh;
```

## Limits

32 steps, 100,000 edges looked at, 10,000 rows. More fails with `RDB_LIMIT`. There are no weighted shortest paths and no algorithms such as PageRank.
