use romedb::{CancellationToken, Database, Parameters, Value};

fn request(sql: &str) -> (String, CancellationToken) {
    let body = format!(r#"{{"readOnly":false,"statements":[{{"sql":"{sql}"}}]}}"#);
    (body, CancellationToken::new())
}

#[test]
fn requests_share_one_commit_and_fail_alone() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("app.romedb");
    std::fs::File::create(&path).unwrap();
    let db = Database::create_mvcc(path.to_str().unwrap()).unwrap();
    let c = db.connect().unwrap();
    let q = |sql: &str| c.execute(sql, &Parameters::new()).unwrap().rows;
    q("CREATE TABLE data (id INTEGER PRIMARY KEY)");
    let log = path.with_extension("db-log");
    let log_bytes = || log_content_len(&log);

    let cancelled = request("INSERT INTO data VALUES (9)");
    cancelled.1.cancel();
    let before = log_bytes();
    let outcomes = c
        .execute_atomic_owner_requests(&[
            request("INSERT INTO data VALUES (1)"),
            request("INSERT INTO data VALUES (1)"),
            cancelled,
            request("not a statement"),
            request("INSERT INTO data VALUES (2)"),
        ])
        .unwrap()
        .expect("row changes run together");
    let together = log_bytes() - before;
    let failed = outcomes.iter().map(Result::is_err).collect::<Vec<_>>();
    assert_eq!(failed, [false, true, true, true, false]);
    assert_eq!(
        outcomes[2].as_ref().unwrap_err().code(),
        "RDB_CANCELLED",
        "{outcomes:?}"
    );
    let rows = |ids: &[i64]| {
        ids.iter()
            .map(|id| vec![Value::Integer(*id)])
            .collect::<Vec<_>>()
    };
    assert_eq!(q("SELECT id FROM data ORDER BY id"), rows(&[1, 2]));

    let before = log_bytes();
    for id in [3, 4] {
        let (body, token) = request(&format!("INSERT INTO data VALUES ({id})"));
        c.execute_atomic_request(&body, &token).unwrap();
    }
    assert!(
        together < log_bytes() - before,
        "two commits write two frames"
    );
}

#[test]
fn a_schema_change_is_left_to_run_alone() {
    let db = Database::open(":memory:").unwrap();
    let c = db.connect().unwrap();
    c.execute(
        "CREATE TABLE data (id INTEGER PRIMARY KEY)",
        &Parameters::new(),
    )
    .unwrap();
    let outcome = c
        .execute_atomic_owner_requests(&[
            request("INSERT INTO data VALUES (1)"),
            request("CREATE TABLE other (id INTEGER PRIMARY KEY)"),
        ])
        .unwrap();
    assert!(outcome.is_none());
    let rows = c
        .execute("SELECT * FROM data", &Parameters::new())
        .unwrap()
        .rows;
    assert!(rows.is_empty());
}

#[test]
fn a_deferred_constraint_leaves_every_request_to_run_alone() {
    let db = Database::open(":memory:").unwrap();
    let c = db.connect().unwrap();
    let q = |sql: &str| c.execute(sql, &Parameters::new()).unwrap().rows;
    q("PRAGMA foreign_keys=ON");
    q("CREATE TABLE parent (id INTEGER PRIMARY KEY)");
    q("CREATE TABLE child (id INTEGER PRIMARY KEY, p INTEGER REFERENCES parent(id) DEFERRABLE INITIALLY DEFERRED)");
    let outcome = c
        .execute_atomic_owner_requests(&[
            request("INSERT INTO parent VALUES (1)"),
            request("INSERT INTO child VALUES (1, 7)"),
        ])
        .unwrap();
    assert!(outcome.is_none());
    assert!(q("SELECT id FROM parent").is_empty());
    assert!(q("SELECT id FROM child").is_empty());
}

#[test]
fn requests_that_share_a_commit_have_only_their_own_limits() {
    let c = Database::open(":memory:").unwrap().connect().unwrap();
    c.execute(
        "CREATE TABLE data (id INTEGER PRIMARY KEY)",
        &Parameters::new(),
    )
    .unwrap();
    let insert = |first: u32, limits: &str| {
        let last = first + 100_000;
        let body = format!(
            r#"{{"readOnly":false,"statements":[{{"sql":"WITH RECURSIVE n(v) AS (SELECT {first} UNION ALL SELECT v+1 FROM n WHERE v<{last}) INSERT INTO data SELECT v FROM n"}}]{limits}}}"#
        );
        (body, CancellationToken::new())
    };
    let outcomes = c
        .execute_atomic_owner_requests(&[
            insert(1, ""),
            insert(200_001, r#","workLimits":{"rowMutations":100000}"#),
        ])
        .unwrap()
        .expect("row changes run together");
    assert!(outcomes[0].is_ok(), "{outcomes:?}");
    assert_eq!(outcomes[1].as_ref().unwrap_err().code(), "RDB_LIMIT");
    let (body, token) = insert(400_001, "");
    let error = c.execute_atomic_request(&body, &token).unwrap_err();
    assert_eq!(error.code(), "RDB_LIMIT");
    let count = c.execute("SELECT count(*) FROM data", &Parameters::new());
    assert_eq!(count.unwrap().rows, [[Value::Integer(100_001)]]);
}

#[test]
fn text_documents_of_requests_together_share_one_segment() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("app.romedb");
    std::fs::File::create(&path).unwrap();
    let db = Database::create_mvcc(path.to_str().unwrap()).unwrap();
    let c = db.connect().unwrap();
    let q = |sql: &str| c.execute(sql, &Parameters::new()).unwrap().rows;
    q("CREATE TABLE articles");
    q("CREATE SEARCH INDEX articles_text ON articles(body) USING FULLTEXT");
    let log = path.with_extension("db-log");
    let log_bytes = || log_content_len(&log);
    let insert = |key: &str| {
        request(&format!(
            "INSERT INTO articles {{id:type::record('articles','{key}'),body:'shared {key}'}}"
        ))
    };
    let hits = |word: &str| {
        q(&format!(
            "SELECT id FROM search::text('articles_text','{word}',100)"
        ))
        .len()
    };

    let before = log_bytes();
    let mut requests = (0..8).map(|n| insert(&format!("a{n}"))).collect::<Vec<_>>();
    requests.insert(3, insert("a1"));
    let outcomes = c
        .execute_atomic_owner_requests(&requests)
        .unwrap()
        .expect("row changes run together");
    let together = log_bytes() - before;
    let failed = outcomes.iter().filter(|outcome| outcome.is_err()).count();
    assert_eq!(failed, 1, "{outcomes:?}");
    assert_eq!(hits("shared"), 8);
    assert_eq!(hits("a1"), 1);

    let before = log_bytes();
    for n in 0..8 {
        let (body, token) = insert(&format!("b{n}"));
        c.execute_atomic_owner_request(&body, &token).unwrap();
    }
    let alone = log_bytes() - before;
    assert!(together * 2 < alone, "together {together}, alone {alone}");
    assert_eq!(hits("shared"), 16);
}

/// The log file ends with zeros that the next commits write over.
fn log_content_len(log: &std::path::Path) -> usize {
    let bytes = std::fs::read(log).unwrap();
    bytes.iter().rposition(|byte| *byte != 0).unwrap() + 1
}
