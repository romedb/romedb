//! A subquery in FROM can read columns of the outer query, as in SQLite.
use romedb::{Connection, Database, Parameters, Value};

fn run(connection: &Connection, sql: &str) -> Vec<Vec<Value>> {
    connection
        .execute(sql, &Parameters::new())
        .unwrap_or_else(|error| panic!("{sql}: {error}"))
        .rows
}

fn setup() -> (Database, Connection) {
    let database = Database::open(":memory:").unwrap();
    let connection = database.connect().unwrap();
    for sql in [
        "CREATE TABLE t(id INTEGER, seen INTEGER)",
        "INSERT INTO t VALUES(1,0),(2,0),(9,0)",
        "CREATE TABLE o(x INTEGER, y INTEGER)",
        "INSERT INTO o VALUES(1,5),(3,7),(4,1)",
        "CREATE TABLE posts",
        "INSERT INTO posts {id: posts:a, n: 1, tags: ['x', 'y']}",
        "INSERT INTO posts {id: posts:b, n: 9, tags: []}",
        "CREATE TABLE notes",
        "INSERT INTO notes {id: notes:1, x: 3, y: 7, post: posts:a}",
        "INSERT INTO notes {id: notes:2, x: 4, y: 1, post: posts:a}",
    ] {
        run(&connection, sql);
    }
    (database, connection)
}

fn integers(rows: &[&[Option<i64>]]) -> Vec<Vec<Value>> {
    rows.iter()
        .map(|row| {
            row.iter()
                .map(|value| value.map_or(Value::Null, Value::Integer))
                .collect()
        })
        .collect()
}

#[test]
fn from_subqueries_read_outer_columns_of_tables() {
    let (_database, connection) = setup();
    let all = integers(&[&[Some(1), Some(8)], &[Some(2), Some(8)], &[Some(9), None]]);
    for sql in [
        "SELECT id,(SELECT sum(q) FROM (SELECT y AS q FROM o WHERE x>t.id)) FROM t ORDER BY id",
        "SELECT id,(SELECT sum(q) FROM (SELECT y AS q FROM o WHERE x>id)) FROM t ORDER BY id",
        "SELECT z.id,(SELECT sum(d.q) FROM (SELECT y AS q FROM o WHERE x>z.id) AS d) FROM t AS z ORDER BY z.id",
        "SELECT id,(SELECT sum(q) FROM (SELECT * FROM (SELECT y AS q FROM o WHERE x>t.id))) FROM t ORDER BY id",
        "SELECT id,(SELECT sum(o.q) FROM (SELECT y AS q FROM o WHERE x>t.id) AS o) FROM t ORDER BY id",
        "SELECT id,(SELECT sum(q) FROM (SELECT y AS q FROM o WHERE x>t.id UNION ALL SELECT NULL)) FROM t ORDER BY id",
        "SELECT id,(SELECT (SELECT sum(q) FROM (SELECT y AS q FROM o WHERE x>t.id))) FROM t ORDER BY id",
        "SELECT id,(SELECT sum(a.y) FROM (SELECT x FROM o WHERE x>t.id) AS b JOIN o AS a ON a.x=b.x) FROM t ORDER BY id",
        "WITH u AS (SELECT id FROM t) SELECT id,(SELECT sum(q) FROM (SELECT y AS q FROM o WHERE x>u.id)) FROM u ORDER BY id",
    ] {
        assert_eq!(run(&connection, sql), all, "{sql}");
    }
}

#[test]
fn from_subqueries_read_outer_columns_in_every_clause() {
    let (_database, connection) = setup();
    for (sql, expected) in [
        ("SELECT count(*) FROM t WHERE (SELECT sum(q) FROM (SELECT y AS q FROM o WHERE x>t.id))=8", 2),
        ("SELECT id FROM t ORDER BY (SELECT sum(q) FROM (SELECT y AS q FROM o WHERE x>t.id)),id LIMIT 1", 9),
        ("SELECT max(id) FROM t WHERE 7 IN (SELECT q FROM (SELECT y AS q FROM o WHERE x>t.id))", 2),
        ("SELECT id FROM t WHERE NOT EXISTS(SELECT q FROM (SELECT y AS q FROM o WHERE x>t.id))", 9),
        ("SELECT id FROM t GROUP BY id HAVING (SELECT count(*) FROM (SELECT y FROM o WHERE x>t.id))=0", 9),
    ] {
        assert_eq!(run(&connection, sql), integers(&[&[Some(expected)]]), "{sql}");
    }
}

#[test]
fn from_subqueries_read_outer_values_of_collections() {
    let (_database, connection) = setup();
    let all = integers(&[&[Some(1), Some(8)], &[Some(9), None]]);
    for sql in [
        "SELECT p.n,(SELECT sum(d.q) FROM (SELECT y AS q FROM o WHERE x>p.n) AS d) FROM posts p ORDER BY p.n",
        "SELECT p.n,(SELECT sum(d.q) FROM (SELECT c.y AS q FROM notes c WHERE c.x>p.n) AS d) FROM posts p ORDER BY p.n",
        "SELECT p.n,(SELECT sum(d.q) FROM (SELECT c.y AS q FROM notes c WHERE c.post=p.id) AS d) FROM posts p ORDER BY p.n",
    ] {
        assert_eq!(run(&connection, sql), all, "{sql}");
    }
}

#[test]
fn union_queries_in_exists_read_the_outer_query_in_nested_subqueries() {
    let (_database, connection) = setup();
    for (sql, expected) in [
        (
            "SELECT id FROM t WHERE EXISTS(SELECT o.x FROM o WHERE o.x IN (SELECT e.x FROM o e WHERE e.x>t.id) UNION SELECT y FROM o WHERE x=t.id) ORDER BY id",
            &[1, 2][..],
        ),
        (
            "SELECT id FROM t WHERE NOT EXISTS(SELECT y FROM o WHERE x=t.id UNION ALL SELECT o.x FROM o WHERE o.x IN (SELECT e.x FROM o e WHERE e.x>t.id)) ORDER BY id",
            &[9],
        ),
        (
            "SELECT id FROM t WHERE EXISTS(SELECT 1 FROM (SELECT x FROM o WHERE x IN (SELECT e.x FROM o e WHERE e.x>t.id) UNION SELECT y FROM o WHERE x=t.id) AS d) ORDER BY id",
            &[1, 2],
        ),
        (
            "SELECT p.n FROM posts p WHERE EXISTS(SELECT o.x FROM o WHERE o.x IN (SELECT e.x FROM o e WHERE e.x>p.n) UNION SELECT y FROM o WHERE x=p.n) ORDER BY p.n",
            &[1],
        ),
        (
            "SELECT p.n FROM posts p WHERE EXISTS(SELECT c.x FROM notes c WHERE c.x IN (SELECT e.x FROM notes e WHERE e.x>p.n) UNION SELECT y FROM o WHERE x=p.n) ORDER BY p.n",
            &[1],
        ),
    ] {
        let expected = expected.iter().map(|id| vec![Value::Integer(*id)]);
        assert_eq!(run(&connection, sql), expected.collect::<Vec<_>>(), "{sql}");
    }
}

#[test]
fn nested_memberships_in_union_queries_keep_the_collation_of_their_column() {
    let (_database, connection) = setup();
    for sql in [
        "CREATE TABLE words(word TEXT COLLATE NOCASE, n INTEGER)",
        "INSERT INTO words VALUES('Ann',1),('bob',9)",
    ] {
        run(&connection, sql);
    }
    for outer in ["t p WHERE p.id", "posts p WHERE p.n"] {
        let column = outer.rsplit('.').next().unwrap();
        let sql = format!(
            "SELECT count(*) FROM {outer}=1 AND EXISTS(SELECT 1 WHERE ('ANN'||'') IN (SELECT w.word FROM words w WHERE w.n=p.{column}) UNION SELECT y FROM o WHERE x=p.{column}+100)"
        );
        assert_eq!(run(&connection, &sql), integers(&[&[Some(1)]]), "{sql}");
    }
}

#[test]
fn from_subqueries_read_outer_columns_in_writes() {
    let (_database, connection) = setup();
    run(
        &connection,
        "UPDATE t SET seen=(SELECT count(*) FROM (SELECT y FROM o WHERE x>t.id))",
    );
    assert_eq!(
        run(&connection, "SELECT id,seen FROM t ORDER BY id"),
        integers(&[
            &[Some(1), Some(2)],
            &[Some(2), Some(2)],
            &[Some(9), Some(0)]
        ])
    );
    run(
        &connection,
        "INSERT INTO t SELECT id+100,(SELECT count(*) FROM (SELECT y FROM o WHERE x>t.id)) FROM t WHERE id=1",
    );
    assert_eq!(
        run(&connection, "SELECT seen FROM t WHERE id=101"),
        integers(&[&[Some(2)]])
    );
    run(
        &connection,
        "DELETE FROM t WHERE (SELECT count(*) FROM (SELECT y FROM o WHERE x>t.id))=0",
    );
    assert_eq!(
        run(&connection, "SELECT id FROM t ORDER BY id"),
        integers(&[&[Some(1)], &[Some(2)]])
    );
}

#[test]
fn unknown_names_in_from_subqueries_keep_their_error() {
    let (_database, connection) = setup();
    for (sql, name) in [
        (
            "SELECT (SELECT q FROM (SELECT y AS q FROM o WHERE x>w.id)) FROM t",
            "no such",
        ),
        (
            "SELECT (SELECT q FROM (SELECT y AS q FROM o WHERE x>missing)) FROM t",
            "no such column: missing",
        ),
        (
            "SELECT (SELECT q FROM (SELECT y AS q FROM missing WHERE y>t.id)) FROM t",
            "no such table",
        ),
        (
            "SELECT a.id FROM t AS a, (SELECT y FROM o WHERE x>a.id)",
            "no such",
        ),
    ] {
        let error = connection
            .execute(sql, &Parameters::new())
            .expect_err(sql)
            .to_string();
        assert!(error.contains(name), "{sql}: {error}");
        assert!(!error.contains("__romedb"), "{sql}: {error}");
    }
}

#[test]
fn union_queries_read_the_outer_query_two_subqueries_down() {
    let (_database, connection) = setup();
    for (sql, expected) in [
        ("SELECT id FROM t WHERE EXISTS(SELECT 1 FROM o WHERE x>99 UNION SELECT o.x FROM o WHERE o.x IN (SELECT e.x FROM o e WHERE e.y IN (SELECT f.y FROM o f WHERE f.x>t.id))) ORDER BY id", &[1, 2][..]),
        ("SELECT id FROM t WHERE EXISTS(SELECT 1 FROM o WHERE x>99 UNION SELECT o.x FROM o WHERE o.x IN (SELECT e.x FROM o e WHERE e.x<(SELECT count(*) FROM o f WHERE f.x>t.id))) ORDER BY id", &[1, 2]),
        ("SELECT p.n FROM posts p WHERE EXISTS(SELECT 1 FROM o WHERE x>99 UNION SELECT o.x FROM o WHERE o.x IN (SELECT e.x FROM o e WHERE e.y IN (SELECT f.y FROM o f WHERE f.x>p.n))) ORDER BY p.n", &[1]),
        ("SELECT p.n FROM posts p WHERE EXISTS(SELECT 1 FROM o WHERE x>99 UNION SELECT o.x FROM o WHERE o.x IN (SELECT e.x FROM notes e WHERE e.x>p.n AND e.x>(SELECT count(*) FROM o f WHERE f.x>p.n))) ORDER BY p.n", &[1]),
        ("SELECT p.n FROM posts p WHERE EXISTS(SELECT 1 FROM o WHERE x>99 UNION SELECT o.x FROM o WHERE o.y IN (SELECT e.y FROM o e WHERE e.x>p.n AND e.x IN (SELECT f.x FROM notes f WHERE f.x>p.n))) ORDER BY p.n", &[1]),
        ("SELECT p.n FROM posts p WHERE p.n NOT IN (SELECT 5 FROM o WHERE x>99 UNION SELECT o.x FROM o WHERE o.y IN (SELECT e.y FROM o e WHERE e.x>p.n AND e.x IN (SELECT f.x FROM notes f WHERE f.x>p.n))) ORDER BY p.n", &[1, 9]),
    ] {
        let expected = expected.iter().map(|id| vec![Value::Integer(*id)]);
        assert_eq!(run(&connection, sql), expected.collect::<Vec<_>>(), "{sql}");
    }
}

#[test]
fn the_first_with_query_and_union_queries_read_subqueries_in_from() {
    let (_database, connection) = setup();
    for (sql, expected) in [
        ("WITH b AS (SELECT q.x FROM (SELECT x+1 AS x FROM o) AS q) SELECT x FROM b ORDER BY x", &[2, 4, 5][..]),
        ("WITH b AS (SELECT q.x FROM (SELECT x FROM notes) AS q), a AS (SELECT 1 AS n) SELECT b.x FROM a, b ORDER BY b.x", &[3, 4]),
        ("WITH b AS (SELECT 4 AS x), c AS (SELECT q.x FROM (SELECT p.x FROM b AS p) AS q UNION SELECT x+1 FROM b) SELECT x FROM c ORDER BY x", &[4, 5]),
        ("SELECT x FROM (WITH b AS (SELECT x FROM notes), c AS (SELECT q.x FROM (SELECT p.x FROM b AS p) AS q UNION SELECT x+10 FROM b) SELECT x FROM c) ORDER BY x", &[3, 4, 13, 14]),
    ] {
        let expected = expected.iter().map(|id| vec![Value::Integer(*id)]);
        assert_eq!(run(&connection, sql), expected.collect::<Vec<_>>(), "{sql}");
    }
}

#[test]
fn a_table_between_two_collections_reads_the_outer_one() {
    let (_database, connection) = setup();
    for (sql, expected) in [
        ("SELECT n.x FROM notes n WHERE n.x IN (SELECT e.x FROM o e WHERE e.x<>n.y AND EXISTS (SELECT 1 FROM notes f WHERE f.x<>e.y)) ORDER BY n.x", &[3, 4][..]),
        ("SELECT n.x FROM notes n WHERE EXISTS (SELECT e.x FROM o e WHERE e.x>n.y AND EXISTS (SELECT 1 FROM notes f WHERE f.x<>e.y)) ORDER BY n.x", &[4]),
        ("SELECT n.x FROM notes n WHERE n.x=(SELECT max(e.x) FROM o e WHERE e.x<>n.y AND EXISTS (SELECT 1 FROM notes f WHERE f.x<>e.y)) ORDER BY n.x", &[4]),
        ("SELECT n.x FROM notes n WHERE n.x IN (SELECT e.x FROM o e WHERE e.x<>n.y AND e.x IN (SELECT o.x FROM o WHERE o.x IN (SELECT f.x FROM notes f WHERE f.x>=e.x))) ORDER BY n.x", &[3, 4]),
        ("SELECT (SELECT count(*) FROM o e WHERE e.x<n.x AND e.y<>(SELECT min(f.y) FROM notes f)) FROM notes n ORDER BY n.x", &[1, 2]),
        ("SELECT n.x FROM notes n WHERE EXISTS (SELECT 9 FROM o WHERE x>99 UNION SELECT e.x FROM o e WHERE e.x>n.y AND EXISTS (SELECT 1 FROM notes f WHERE f.x<>e.y)) ORDER BY n.x", &[4]),
    ] {
        let expected = expected.iter().map(|id| vec![Value::Integer(*id)]);
        assert_eq!(run(&connection, sql), expected.collect::<Vec<_>>(), "{sql}");
    }
}

#[test]
fn nested_with_queries_read_the_names_around_them() {
    let (_database, connection) = setup();
    for (sql, expected) in [
        ("WITH b AS (SELECT 1 AS x), c AS (WITH d AS (SELECT x+1 AS x FROM b) SELECT q.x FROM (SELECT x FROM o) AS q) SELECT x FROM c ORDER BY x", &[1, 3, 4][..]),
        ("SELECT x FROM (WITH b AS (SELECT 1 AS x), c AS (WITH d AS (SELECT x+1 AS x FROM b) SELECT q.x FROM (SELECT x FROM o) AS q, d WHERE q.x>d.x) SELECT x FROM c) ORDER BY x", &[3, 4]),
        ("WITH b AS (SELECT 1 AS x), c AS (WITH d AS (SELECT x+1 AS x FROM b) SELECT q.x FROM (SELECT x FROM o) AS q UNION SELECT q.x FROM (SELECT x+9 AS x FROM d) AS q) SELECT x FROM c ORDER BY x", &[1, 3, 4, 11]),
        ("WITH b AS (SELECT 1 AS x), c AS (WITH b AS (SELECT 2 AS x), d AS (SELECT x FROM b) SELECT q.x FROM (SELECT x FROM d) AS q) SELECT x FROM c", &[2]),
        ("WITH b AS (SELECT 1 AS x) SELECT x FROM (WITH b AS (SELECT 2 AS x) SELECT q.x FROM (SELECT x FROM b) AS q)", &[2]),
        ("WITH b AS (SELECT 1 AS x) SELECT o.x FROM o WHERE o.x IN (WITH d AS (SELECT x+1 AS x FROM b) SELECT q.x+1 FROM (SELECT x FROM d) AS q) ORDER BY o.x", &[3]),
    ] {
        let expected = expected.iter().map(|id| vec![Value::Integer(*id)]);
        assert_eq!(run(&connection, sql), expected.collect::<Vec<_>>(), "{sql}");
    }
}
