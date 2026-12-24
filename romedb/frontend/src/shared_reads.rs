//! Read requests on other connections while one connection writes.
use crate::{
    CancellationToken, Connection, Database, Error, RequestStatementKind, Result, TransactionState,
};
use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{PoisonError, RwLock, RwLockWriteGuard};

/// The engine merges its log into the database file at about 4 MB, but only when no read
/// is running. Above this size the next write waits for the running reads, so that reads
/// that always overlap cannot keep the log growing.
const LONG_LOG_BYTES: u64 = 16 * 1024 * 1024;

/// Shared by the connection that writes a database and the connections that only read it.
/// It tells each read which writes are in its snapshot, and stops the reads when a commit
/// was not confirmed.
///
/// `reading` is always locked before `sequence`.
pub struct SharedReads {
    /// Requests the writer has answered. Locked for writing from just before a commit until
    /// its number is stored, and for reading while a snapshot starts.
    sequence: RwLock<u64>,
    /// Locked for reading during each read. A write that must run without other reads
    /// locks it for writing.
    reading: RwLock<()>,
    stopped: AtomicBool,
    writer_has_temporary_tables: AtomicBool,
    log: PathBuf,
}

/// The result of one read and the last write that its snapshot contains.
pub struct SharedRead {
    pub sequence: u64,
    pub result: String,
}

impl SharedReads {
    pub fn new(database: &std::path::Path) -> Self {
        Self {
            sequence: RwLock::new(0),
            reading: RwLock::new(()),
            stopped: AtomicBool::new(false),
            writer_has_temporary_tables: AtomicBool::new(false),
            log: database.with_extension("db-log"),
        }
    }

    /// Open a connection for `execute_shared_read`. No commit runs while it reads the
    /// catalog.
    pub fn open_reader(&self, database: &Database) -> Result<Connection> {
        let _reading = self.reading.read().unwrap_or_else(PoisonError::into_inner);
        let _published = self.sequence.read().map_err(|_| outcome_unknown())?;
        let connection = database.connect()?;
        connection.execute("PRAGMA foreign_keys=ON", &crate::Parameters::new())?;
        Ok(connection)
    }

    /// Whether another connection than the writer can run a read that must contain every
    /// write up to `sequence`. The writer can still have that write in its queue, and
    /// only the writer sees its temporary tables.
    pub fn can_read_after(&self, sequence: u64) -> bool {
        !self.writer_has_temporary_tables.load(Ordering::SeqCst)
            && self
                .sequence
                .read()
                .is_ok_and(|published| sequence <= *published)
    }

    /// Count a write that was answered without running it.
    pub fn count_refused_write(&self) {
        *self
            .sequence
            .write()
            .unwrap_or_else(PoisonError::into_inner) += 1;
    }

    /// Refuse every later read. Call it when the outcome of a commit is not known.
    pub fn stop(&self) {
        self.stopped.store(true, Ordering::SeqCst);
    }

    /// A panic during a commit also leaves its outcome unknown.
    pub fn is_stopped(&self) -> bool {
        self.stopped.load(Ordering::SeqCst) || self.sequence.is_poisoned()
    }

    fn log_is_long(&self) -> bool {
        std::fs::metadata(&self.log).is_ok_and(|log| log.len() >= LONG_LOG_BYTES)
    }
}

impl Connection {
    /// Run a read request beside the writer of the same database, with
    /// `RequestBudget::for_owner`.
    pub fn execute_shared_read(
        &self,
        body: &str,
        token: &CancellationToken,
        shared: &SharedReads,
    ) -> Result<SharedRead> {
        let read = crate::parser_stack(|| {
            self.with_request(
                body,
                token,
                crate::request::owner_budget,
                |statements, budget| {
                    if statements.iter().any(changes_the_database) {
                        return Err(Error::Unsupported("a shared read cannot write".into()));
                    }
                    let _reading = shared
                        .reading
                        .read()
                        .unwrap_or_else(PoisonError::into_inner);
                    let published = shared.sequence.read().map_err(|_| outcome_unknown())?;
                    if shared.is_stopped() {
                        return Err(outcome_unknown());
                    }
                    let sequence = *published;
                    let result = self.atomic(|| {
                        drop(published);
                        self.request_response(statements, budget, token)
                    })?;
                    Ok(SharedRead { sequence, result })
                },
            )
        });
        if self.has_unknown_outcome(&read) {
            shared.stop();
        }
        read
    }
}

fn changes_the_database(statement: &crate::PreparedRequestStatement<'_>) -> bool {
    matches!(
        statement.kind,
        RequestStatementKind::Write | RequestStatementKind::Schema
    )
}

/// Keeps reads out of the parts of a write that they must not overlap.
pub(crate) struct SharedWrite<'a> {
    shared: Option<&'a SharedReads>,
    schema_version: u32,
    without_reads: RefCell<Option<RwLockWriteGuard<'a, ()>>>,
    commit: RefCell<Option<RwLockWriteGuard<'a, u64>>>,
}

impl<'a> SharedWrite<'a> {
    pub(crate) fn new(connection: &Connection, shared: Option<&'a SharedReads>) -> Self {
        let write = Self {
            shared,
            schema_version: connection.schema_version(),
            without_reads: RefCell::default(),
            commit: RefCell::default(),
        };
        if shared.is_some_and(SharedReads::log_is_long) {
            write.wait_for_reads();
        }
        write
    }

    pub(crate) fn before_statements(&self, statements: &[crate::PreparedRequestStatement<'_>]) {
        if statements
            .iter()
            .any(|statement| statement.kind == RequestStatementKind::Schema)
        {
            self.wait_for_reads();
        }
    }

    /// An insert can also change the schema: it creates a collection that is missing.
    pub(crate) fn before_commit(&self, connection: &Connection) {
        if connection.schema_version() != self.schema_version {
            self.wait_for_reads();
        }
        *self.commit.borrow_mut() = self.lock_sequence();
    }

    /// `answered` is the number of requests that now have an outcome, or `None` when the
    /// outcome of the commit is not known.
    pub(crate) fn finish(self, connection: &Connection, answered: Option<u64>) {
        let Some(shared) = self.shared else { return };
        let commit = self.commit.take().or_else(|| self.lock_sequence());
        match (answered, commit) {
            (Some(answered), Some(mut sequence)) => *sequence += answered,
            _ => shared.stop(),
        }
        if self.without_reads.borrow().is_some() {
            shared
                .writer_has_temporary_tables
                .store(connection.has_temporary_tables(), Ordering::SeqCst);
        }
    }

    fn wait_for_reads(&self) {
        let mut without_reads = self.without_reads.borrow_mut();
        if without_reads.is_none() {
            *without_reads = self.shared.map(|shared| {
                shared
                    .reading
                    .write()
                    .unwrap_or_else(PoisonError::into_inner)
            });
        }
    }

    fn lock_sequence(&self) -> Option<RwLockWriteGuard<'a, u64>> {
        self.shared.map(|shared| {
            shared
                .sequence
                .write()
                .unwrap_or_else(PoisonError::into_inner)
        })
    }
}

impl Connection {
    pub(crate) fn has_unknown_outcome<T>(&self, outcome: &Result<T>) -> bool {
        self.transaction_state() != TransactionState::Autocommit
            || outcome
                .as_ref()
                .is_err_and(|error| matches!(error.code(), "RDB_STORAGE" | "RDB_ROLLBACK"))
    }

    fn schema_version(&self) -> u32 {
        self.engine.current_schema().schema_version
    }

    fn has_temporary_tables(&self) -> bool {
        self.run("SELECT 1 FROM temp.sqlite_schema LIMIT 1", &[])
            .map_or(true, |rows| !rows.is_empty())
    }
}

fn outcome_unknown() -> Error {
    Error::Storage("the outcome of a commit is not known; close and reopen the database".into())
}
