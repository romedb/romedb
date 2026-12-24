//! Reads on their own connections while one connection writes.
#![cfg(unix)]
use romedb::{CancellationToken, Connection, Database, Parameters, SharedReads};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use turso_core::io::{
    clock::{Clock, MonotonicInstant, WallClockInstant},
    FileSyncType, UnixIO,
};
use turso_core::{Buffer, Completion, CompletionError, File, OpenFlags, IO};

struct Shared {
    _folder: tempfile::TempDir,
    database: Database,
    reads: SharedReads,
    log: std::path::PathBuf,
}

fn open(io: Arc<dyn IO>) -> (Shared, Connection) {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("app.romedb");
    let database = Database::open_with_io(path.to_str().unwrap(), io).unwrap();
    let writer = database.connect().unwrap();
    writer
        .execute("PRAGMA journal_mode=mvcc", &Parameters::new())
        .unwrap();
    let shared = Shared {
        _folder: folder,
        database,
        reads: SharedReads::new(&path),
        log: path.with_extension("db-log"),
    };
    (shared, writer)
}

impl Shared {
    fn write(&self, writer: &Connection, statements: &[&str]) -> romedb::Result<String> {
        let body = body(false, statements);
        writer.execute_atomic_owner_write_beside_reads(
            &body,
            &CancellationToken::new(),
            &self.reads,
        )
    }

    fn read(&self, reader: &Connection, sql: &str) -> romedb::Result<(u64, u64)> {
        let body = body(true, &[sql]);
        let read = reader.execute_shared_read(&body, &CancellationToken::new(), &self.reads)?;
        let rows = read.result.split("\"rows\":").nth(1).unwrap();
        let number = rows.split('"').find_map(|part| part.parse().ok());
        Ok((read.sequence, number.expect(rows)))
    }
}

fn body(read_only: bool, statements: &[&str]) -> String {
    let statements = statements
        .iter()
        .map(|sql| format!(r#"{{"sql":"{sql}"}}"#))
        .collect::<Vec<_>>();
    format!(
        r#"{{"readOnly":{read_only},"statements":[{}]}}"#,
        statements.join(",")
    )
}

#[test]
fn every_read_reports_the_writes_in_its_snapshot() {
    let (shared, writer) = open(Arc::new(UnixIO::new().unwrap()));
    let create = "CREATE TABLE counter (n INTEGER)";
    shared
        .write(&writer, &[create, "INSERT INTO counter VALUES (1)"])
        .unwrap();
    let finished = AtomicBool::new(false);
    std::thread::scope(|threads| {
        for _ in 0..3 {
            threads.spawn(|| {
                let reader = shared.reads.open_reader(&shared.database).unwrap();
                let mut last = 0;
                while !finished.load(Ordering::SeqCst) || last == 0 {
                    let (sequence, number) = shared.read(&reader, "SELECT n FROM counter").unwrap();
                    assert_eq!(sequence, number);
                    assert!(sequence >= last);
                    last = sequence;
                }
            });
        }
        for n in 2..=400 {
            let update = format!("UPDATE counter SET n = {n}");
            let change = match n % 40 {
                0 => format!("CREATE TABLE extra{n} (id INTEGER)"),
                20 => format!("INSERT INTO collection{n} {{n: 1}}"),
                _ => "SELECT 1".into(),
            };
            shared.write(&writer, &[&change, &update]).unwrap();
            assert!(shared.reads.can_read_after(n));
            assert!(!shared.reads.can_read_after(n + 1));
        }
        finished.store(true, Ordering::SeqCst);
    });
}

#[test]
fn reads_that_end_do_not_refuse_writes() {
    let (shared, writer) = open(Arc::new(UnixIO::new().unwrap()));
    shared
        .write(
            &writer,
            &[
                "CREATE TABLE counter (n INTEGER)",
                "INSERT INTO counter VALUES (0)",
            ],
        )
        .unwrap();
    let finished = AtomicBool::new(false);
    std::thread::scope(|threads| {
        for _ in 0..3 {
            threads.spawn(|| {
                let reader = shared.reads.open_reader(&shared.database).unwrap();
                while !finished.load(Ordering::SeqCst) {
                    shared.read(&reader, "SELECT n FROM counter").unwrap();
                }
            });
        }
        let outcomes = (0..1500)
            .map(|_| shared.write(&writer, &["UPDATE counter SET n = n + 1"]))
            .collect::<Vec<_>>();
        finished.store(true, Ordering::SeqCst);
        let refused = outcomes.iter().filter_map(|outcome| outcome.as_ref().err());
        assert_eq!(
            refused.map(romedb::Error::code).collect::<Vec<_>>(),
            [""; 0]
        );
    });
}

#[test]
fn reads_and_writes_beside_each_other_have_only_their_own_limits() {
    let (shared, writer) = open(Arc::new(UnixIO::new().unwrap()));
    let reader = shared.reads.open_reader(&shared.database).unwrap();
    let above_the_hosted_limits =
        r#"{"rowsRead":2000000,"rowMutations":200000,"vmSteps":20000000}"#;
    let with_limits = |read_only, sql: &str, limits: &str| {
        let body = body(read_only, &[sql]);
        format!(
            r#"{},"workLimits":{limits}}}"#,
            body.strip_suffix('}').unwrap()
        )
    };
    let token = CancellationToken::new();
    let create = with_limits(
        false,
        "CREATE TABLE data (n INTEGER)",
        above_the_hosted_limits,
    );
    writer
        .execute_atomic_owner_write_beside_reads(&create, &token, &shared.reads)
        .unwrap();
    let inserts = ["1", "2"].map(|n| {
        let sql = format!("INSERT INTO data VALUES ({n})");
        let body = with_limits(false, &sql, above_the_hosted_limits);
        (body, token.clone())
    });
    let outcomes = writer
        .execute_atomic_owner_writes_beside_reads(&inserts, &shared.reads)
        .unwrap()
        .unwrap();
    assert!(outcomes.iter().all(Result::is_ok));
    let read = |limits| {
        let body = with_limits(true, "SELECT count(*) FROM data", limits);
        reader.execute_shared_read(&body, &token, &shared.reads)
    };
    assert_eq!(read(above_the_hosted_limits).unwrap().sequence, 3);
    assert_eq!(read(r#"{"vmSteps":1}"#).err().unwrap().code(), "RDB_LIMIT");
}

#[test]
fn reads_that_always_overlap_do_not_keep_the_log_growing() {
    let (shared, writer) = open(Arc::new(UnixIO::new().unwrap()));
    shared
        .write(&writer, &["CREATE TABLE data (body TEXT)"])
        .unwrap();
    let finished = AtomicBool::new(false);
    let largest = std::thread::scope(|threads| {
        for _ in 0..3 {
            threads.spawn(|| {
                let reader = shared.reads.open_reader(&shared.database).unwrap();
                let slow = "WITH RECURSIVE t(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM t WHERE n < 20000) SELECT max(n) FROM t";
                while !finished.load(Ordering::SeqCst) {
                    shared.read(&reader, slow).unwrap();
                }
            });
        }
        let mut largest = 0;
        for _ in 0..50 {
            shared
                .write(
                    &writer,
                    &["INSERT INTO data VALUES (hex(zeroblob(500000)))"],
                )
                .unwrap();
            largest = largest.max(std::fs::metadata(&shared.log).unwrap().len());
        }
        finished.store(true, Ordering::SeqCst);
        largest
    });
    assert!(
        largest < 20 * 1024 * 1024,
        "the log grew to {largest} bytes"
    );
}

#[test]
fn a_commit_that_is_not_confirmed_stops_the_reads() {
    let io = Arc::new(FailingIo::new());
    let (shared, writer) = open(io.clone());
    shared
        .write(
            &writer,
            &[
                "CREATE TABLE counter (n INTEGER)",
                "INSERT INTO counter VALUES (1)",
            ],
        )
        .unwrap();
    let reader = shared.reads.open_reader(&shared.database).unwrap();
    assert_eq!(
        shared.read(&reader, "SELECT n FROM counter").unwrap(),
        (1, 1)
    );

    let refused = shared.write(
        &writer,
        &["INSERT INTO missing VALUES (1)", "not a statement"],
    );
    assert!(refused.is_err());
    assert!(!shared.reads.is_stopped());

    io.fail.store(true, Ordering::SeqCst);
    let error = shared
        .write(&writer, &["UPDATE counter SET n = 2"])
        .unwrap_err();
    assert_eq!(error.code(), "RDB_STORAGE");
    assert!(shared.reads.is_stopped());
    let error = shared.read(&reader, "SELECT n FROM counter").unwrap_err();
    assert_eq!(error.code(), "RDB_STORAGE");
}

struct FailingIo {
    inner: UnixIO,
    fail: Arc<AtomicBool>,
}

impl FailingIo {
    fn new() -> Self {
        Self {
            inner: UnixIO::new().unwrap(),
            fail: Arc::default(),
        }
    }
}

impl Clock for FailingIo {
    fn current_time_monotonic(&self) -> MonotonicInstant {
        self.inner.current_time_monotonic()
    }
    fn current_time_wall_clock(&self) -> WallClockInstant {
        self.inner.current_time_wall_clock()
    }
}

impl IO for FailingIo {
    fn open_file(
        &self,
        path: &str,
        flags: OpenFlags,
        direct: bool,
    ) -> turso_core::Result<Arc<dyn File>> {
        Ok(Arc::new(FailingFile {
            inner: self.inner.open_file(path, flags, direct)?,
            fail: self.fail.clone(),
        }))
    }
    fn remove_file(&self, path: &str) -> turso_core::Result<()> {
        self.inner.remove_file(path)
    }
    fn step(&self) -> turso_core::Result<()> {
        self.inner.step()
    }
}

struct FailingFile {
    inner: Arc<dyn File>,
    fail: Arc<AtomicBool>,
}

impl File for FailingFile {
    fn lock_file(&self, exclusive: bool) -> turso_core::Result<()> {
        self.inner.lock_file(exclusive)
    }
    fn unlock_file(&self) -> turso_core::Result<()> {
        self.inner.unlock_file()
    }
    fn pread(&self, pos: u64, c: Completion) -> turso_core::Result<Completion> {
        self.inner.pread(pos, c)
    }
    fn pwrite(&self, pos: u64, b: Arc<Buffer>, c: Completion) -> turso_core::Result<Completion> {
        self.inner.pwrite(pos, b, c)
    }
    fn sync(&self, c: Completion, kind: FileSyncType) -> turso_core::Result<Completion> {
        if self.fail.load(Ordering::SeqCst) {
            c.error(CompletionError::IOError(
                std::io::ErrorKind::Other,
                "injected sync failure",
            ));
            return Ok(c);
        }
        self.inner.sync(c, kind)
    }
    fn size(&self) -> turso_core::Result<u64> {
        self.inner.size()
    }
    fn truncate(&self, len: u64, c: Completion) -> turso_core::Result<Completion> {
        self.inner.truncate(len, c)
    }
}
