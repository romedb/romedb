//! Plain field paths follow record links in every clause.
use romedb::{Connection, Database, Parameters, QueryResult, ResultLimits, Value};

fn q(c: &Connection, sql: &str) -> QueryResult {
    c.execute(sql, &Parameters::new())
        .unwrap_or_else(|error| panic!("{sql}: {error}"))
}
fn s(value: &str) -> Value {
    Value::String(value.into())
}
fn i(value: i64) -> Value {
    Value::Integer(value)
}
fn setup(c: &Connection) {
    for sql in [
        "INSERT INTO teams:t1 {name:'Red',city:{name:'Hanoi'}}",
        "INSERT INTO people:linh {name:'Linh',age:30,team:teams:t1,tags:['a','b']}",
        "INSERT INTO people:minh {name:'Minh',age:20,boss:people:linh}",
        "INSERT INTO posts:a {title:'A',author:people:minh}",
        "INSERT INTO posts:b {title:'B',author:people:linh}",
        "INSERT INTO posts:c {title:'C',author:people:linh}",
        "INSERT INTO posts:d {title:'D',author:people:nobody}",
        "INSERT INTO posts:e {title:'E',author:{name:'Embedded',age:40}}",
        "INSERT INTO posts:f {title:'F'}",
    ] {
        q(c, sql);
    }
}
fn open() -> (Database, Connection) {
    let db = Database::open(":memory:").unwrap();
    let c = db.connect().unwrap();
    setup(&c);
    (db, c)
}

#[test]
fn projections_follow_links_of_any_depth_and_keep_embedded_values() {
    let (_db, c) = open();
    let result = q(
        &c,
        "SELECT p.title,p.author.name,p.author.team.city.name AS city,p.author.tags AS tags FROM posts p ORDER BY p.title",
    );
    assert_eq!(result.columns, ["title", "name", "city", "tags"]);
    let tags = Value::Array(vec![s("a"), s("b")]);
    assert_eq!(
        result.rows,
        vec![
            vec![s("A"), s("Minh"), Value::Null, Value::Null],
            vec![s("B"), s("Linh"), s("Hanoi"), tags.clone()],
            vec![s("C"), s("Linh"), s("Hanoi"), tags],
            vec![s("D"), Value::Null, Value::Null, Value::Null],
            vec![s("E"), s("Embedded"), Value::Null, Value::Null],
            vec![s("F"), Value::Null, Value::Null, Value::Null],
        ]
    );
    // The collection name works like an alias, and the link itself stays typed.
    let row = &q(
        &c,
        "SELECT posts.author.name,author,posts.author.id FROM posts WHERE title='A'",
    )
    .rows[0];
    assert_eq!(row[0], s("Minh"));
    assert!(matches!(&row[1], Value::Record(record) if record.table == "people"));
    assert_eq!(row[1], row[2]);
    // A link from a linked record, back into the same collection.
    assert_eq!(
        q(
            &c,
            "SELECT p.author.boss.team.name FROM posts p WHERE p.title='A'"
        )
        .rows,
        vec![vec![s("Red")]]
    );
}

#[test]
fn filters_grouping_ordering_and_expressions_use_linked_values() {
    let (_db, c) = open();
    q(
        &c,
        "INSERT INTO lists:l {members:['x',people:linh,people:minh]}",
    );
    for (sql, expected) in [
        (
            "SELECT p.title FROM posts p WHERE p.author.name='Linh' ORDER BY p.title",
            vec![vec![s("B")], vec![s("C")]],
        ),
        (
            "SELECT p.title FROM posts p WHERE p.author.age>=30 ORDER BY p.author.age DESC,p.title DESC",
            vec![vec![s("E")], vec![s("C")], vec![s("B")]],
        ),
        (
            "SELECT p.author.name AS name,count(*) AS n FROM posts p WHERE p.author.name IS NOT NULL GROUP BY p.author.name ORDER BY n DESC,name",
            vec![vec![s("Linh"), i(2)], vec![s("Embedded"), i(1)], vec![s("Minh"), i(1)]],
        ),
        (
            "SELECT p.author.name AS name,sum(p.author.age) AS total FROM posts p GROUP BY name HAVING sum(p.author.age)>30 ORDER BY total DESC",
            vec![vec![s("Linh"), i(60)], vec![s("Embedded"), i(40)]],
        ),
        (
            "SELECT DISTINCT p.author.name AS name FROM posts p ORDER BY name",
            vec![vec![Value::Null], vec![s("Embedded")], vec![s("Linh")], vec![s("Minh")]],
        ),
        (
            "SELECT upper(p.author.name)||'!' FROM posts p WHERE p.title='B'",
            vec![vec![s("LINH!")]],
        ),
        (
            "SELECT p.title FROM posts p WHERE array::contains(p.author.tags,'a') ORDER BY p.title",
            vec![vec![s("B")], vec![s("C")]],
        ),
        (
            "SELECT p.title FROM posts p WHERE p.author.name IS NULL ORDER BY p.title",
            vec![vec![s("D")], vec![s("F")]],
        ),
        (
            "SELECT p.title FROM posts p WHERE p.author.name IS NULL LIMIT 1",
            vec![vec![s("D")]],
        ),
        (
            "SELECT u.name,(SELECT count(*) FROM posts p WHERE p.author.name=u.name) AS n FROM people u ORDER BY u.name",
            vec![vec![s("Linh"), i(2)], vec![s("Minh"), i(1)]],
        ),
        (
            "WITH named AS (SELECT p.title AS title,p.author.name AS name FROM posts p) SELECT title FROM named WHERE name='Minh'",
            vec![vec![s("A")]],
        ),
        (
            "SELECT x.link.name FROM (SELECT p.author AS link FROM posts p WHERE p.title='B') x",
            vec![vec![s("Linh")]],
        ),
        (
            "SELECT r.value.name AS name FROM lists l CROSS JOIN array::unnest(l.members) r ORDER BY name",
            vec![vec![Value::Null], vec![s("Linh")], vec![s("Minh")]],
        ),
        (
            "SELECT p.title,t.name FROM posts p JOIN teams t ON t.name=p.author.team.name ORDER BY p.title",
            vec![vec![s("B"), s("Red")], vec![s("C"), s("Red")]],
        ),
        (
            "SELECT p.author.name FROM posts p WHERE p.title='A' UNION SELECT p.author.name FROM posts p WHERE p.title='B' ORDER BY 1",
            vec![vec![s("Linh")], vec![s("Minh")]],
        ),
        (
            "SELECT p.title,rank() OVER (ORDER BY p.author.age) AS place FROM posts p WHERE p.author.age IS NOT NULL ORDER BY place,p.title",
            vec![vec![s("A"), i(1)], vec![s("B"), i(2)], vec![s("C"), i(2)], vec![s("E"), i(4)]],
        ),
    ] {
        assert_eq!(q(&c, sql).rows, expected, "{sql}");
    }
}

#[test]
fn many_missing_links_with_a_limit_need_few_rounds() {
    let db = Database::open(":memory:").unwrap();
    let c = db.connect().unwrap();
    q(&c, "INSERT INTO people:last {age:1}");
    for n in 0..300 {
        q(&c, &format!("INSERT INTO people:p{n} {{name:'P{n}'}}"));
        q(
            &c,
            &format!("INSERT INTO posts {{n:{n},author:people:p{n}}}"),
        );
    }
    q(&c, "INSERT INTO posts {n:300,author:people:last}");
    let profile = c
        .profile_select(
            "SELECT p.n FROM posts p WHERE p.author.name IS NULL LIMIT 1",
            &Parameters::new(),
        )
        .unwrap();
    assert_eq!(profile.result.rows, vec![vec![i(300)]]);
    // Two short runs, one that finds all links, one that checks, and the answer.
    assert!(
        profile.metrics.rows_read < 6 * 301,
        "{}",
        profile.metrics.rows_read
    );
}

#[test]
fn links_to_sql_tables_and_link_loops_work() {
    let db = Database::open(":memory:").unwrap();
    let c = db.connect().unwrap();
    q(&c, "CREATE TABLE cities(id TEXT PRIMARY KEY,name TEXT)");
    q(&c, "INSERT INTO cities VALUES('han','Hanoi')");
    q(
        &c,
        "INSERT INTO places:x {city:cities:han,self:places:x,name:'X'}",
    );
    assert_eq!(
        q(
            &c,
            "SELECT p.city.name AS city,p.self.self.self.name AS name FROM places p WHERE p.city.name='Hanoi'"
        )
        .rows,
        vec![vec![s("Hanoi"), s("X")]]
    );
}

#[test]
fn writes_select_and_return_through_links() {
    let (_db, c) = open();
    assert_eq!(
        q(
            &c,
            "UPDATE posts MERGE {hot:true} WHERE posts.author.name='Linh'"
        )
        .affected,
        2
    );
    assert_eq!(
        q(
            &c,
            "UPDATE posts:a MERGE {hot:false} RETURNING posts.author.name AS name"
        )
        .rows,
        vec![vec![s("Minh")]]
    );
    q(&c, "CREATE TABLE report(title TEXT,name TEXT)");
    q(
        &c,
        "INSERT INTO report SELECT p.title,p.author.name FROM posts p WHERE p.author.name IS NOT NULL",
    );
    assert_eq!(
        q(&c, "SELECT title,name FROM report ORDER BY title").rows,
        vec![
            vec![s("A"), s("Minh")],
            vec![s("B"), s("Linh")],
            vec![s("C"), s("Linh")],
            vec![s("E"), s("Embedded")],
        ]
    );
    q(
        &c,
        "INSERT INTO report SELECT 'nested',x.link.name FROM (SELECT p.author AS link FROM posts p WHERE p.title='B') x",
    );
    assert_eq!(
        q(&c, "SELECT name FROM report WHERE title='nested'").rows,
        vec![vec![s("Linh")]]
    );
    q(&c, "CREATE TABLE copies");
    q(
        &c,
        "INSERT INTO copies(title,name) SELECT p.title,p.author.name FROM posts p WHERE p.author.name='Minh'",
    );
    assert_eq!(
        q(&c, "SELECT title,name FROM copies").rows,
        vec![vec![s("A"), s("Minh")]]
    );
    assert_eq!(
        q(&c, "DELETE FROM posts WHERE posts.author.name='Linh'").affected,
        2
    );
}

#[test]
fn transactions_see_their_own_linked_changes_and_limits_apply() {
    let (_db, c) = open();
    q(&c, "BEGIN");
    q(&c, "UPDATE people:minh MERGE {name:'New'}");
    let sql = "SELECT p.author.name FROM posts p WHERE p.title='A'";
    assert_eq!(q(&c, sql).rows, vec![vec![s("New")]]);
    q(&c, "ROLLBACK");
    assert_eq!(q(&c, sql).rows, vec![vec![s("Minh")]]);
    // Only the rows of the answer count, not those of a run without the links.
    let limits = |max_rows, max_payload_bytes| ResultLimits {
        max_rows,
        max_payload_bytes,
    };
    let one = "SELECT p.title FROM posts p WHERE coalesce(p.author.name,'none')='Minh'";
    assert_eq!(
        c.select_with_limits(one, &Parameters::new(), limits(1, 1000))
            .unwrap()
            .rows,
        vec![vec![s("A")]]
    );
    let all = "SELECT p.author.name FROM posts p";
    assert_eq!(
        c.select_with_limits(all, &Parameters::new(), limits(3, 1000))
            .unwrap_err()
            .code(),
        "RDB_LIMIT"
    );
    // Links nobody asks for are not read, and embedded paths need one run.
    let embedded = c
        .profile_select(
            "SELECT p.title,p.author.age FROM posts p WHERE p.title='E'",
            &Parameters::new(),
        )
        .unwrap();
    assert_eq!(embedded.metrics.fetch_batches, 0);
}

#[test]
fn more_links_than_the_limit_are_refused() {
    let db = Database::open(":memory:").unwrap();
    let c = db.connect().unwrap();
    q(&c, "CREATE TABLE posts");
    for start in (0..16_385).step_by(1_000) {
        let rows = (start..(start + 1_000).min(16_385))
            .map(|n| format!("(posts:{n},people:{n})"))
            .collect::<Vec<_>>()
            .join(",");
        q(&c, &format!("INSERT INTO posts(id,author) VALUES {rows}"));
    }
    let error = c
        .execute("SELECT p.author.name FROM posts p", &Parameters::new())
        .unwrap_err();
    assert_eq!(error.code(), "RDB_LIMIT");
    assert_eq!(
        q(&c, "SELECT p.author.name FROM posts p LIMIT 2")
            .rows
            .len(),
        2
    );
}

#[test]
fn an_index_never_hides_a_linked_value() {
    let (_db, c) = open();
    // An indexed path cannot cross a link, so an index cannot change an answer.
    assert!(c
        .execute(
            "CREATE INDEX posts_author_name ON posts(author.name)",
            &Parameters::new()
        )
        .is_err());
    q(&c, "CREATE INDEX people_name ON people(name)");
    assert_eq!(
        q(&c, "SELECT p.title FROM posts p WHERE p.author.name='Minh'").rows,
        vec![vec![s("A")]]
    );
}

#[test]
fn metered_reads_follow_links_and_count_every_run() {
    let (_db, c) = open();
    let p = Parameters::new();
    let limits = ResultLimits {
        max_rows: 100,
        max_payload_bytes: 64 * 1024,
    };
    let reads = |max| romedb::ReadWorkLimits {
        max_rows_read: Some(max),
        max_vm_steps: None,
    };
    let sql = "SELECT p.title, p.author.name FROM posts p WHERE p.author.age = 30 ORDER BY p.title";
    let result = c.select_metered(sql, &p, limits, reads(1000));
    assert_eq!(
        result.outcome.unwrap().rows,
        vec![vec![s("B"), s("Linh")], vec![s("C"), s("Linh")]]
    );
    // Six posts, twice, and at least one read of each linked person.
    assert!(result.work.rows_read >= 14, "{}", result.work.rows_read);
    // The budget covers all runs together, not each one.
    let failed = c.select_metered(sql, &p, limits, reads(8));
    assert_eq!(failed.outcome.unwrap_err().code(), "RDB_CANCELLED");
    assert!(failed.work.read_budget_exhausted);
    // A path without a link still runs once.
    let work = |sql| {
        let result = c.select_metered(sql, &p, limits, reads(1000));
        result.outcome.unwrap();
        result.work.rows_read
    };
    assert_eq!(
        work("SELECT p.author.name.x FROM posts p WHERE p.id=posts:e"),
        work("SELECT p.title FROM posts p WHERE p.id=posts:e")
    );
}
