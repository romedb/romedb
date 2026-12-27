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
