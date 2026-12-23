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
    let log_bytes = || std::fs::metadata(&log).unwrap().len();

    let cancelled = request("INSERT INTO data VALUES (9)");
    cancelled.1.cancel();
    let before = log_bytes();
    let outcomes = c
        .execute_atomic_requests(&[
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
        .execute_atomic_requests(&[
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
        .execute_atomic_requests(&[
            request("INSERT INTO parent VALUES (1)"),
            request("INSERT INTO child VALUES (1, 7)"),
        ])
        .unwrap();
    assert!(outcome.is_none());
    assert!(q("SELECT id FROM parent").is_empty());
    assert!(q("SELECT id FROM child").is_empty());
}
