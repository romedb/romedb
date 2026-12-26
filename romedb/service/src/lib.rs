mod admission;
pub mod directory;
pub mod files;
pub mod http;
mod private;
#[cfg(all(test, unix))]
mod recovery;
mod request;
use admission::{request_slots, Admission, ACTIVE_SLOTS, QUEUED_SLOTS};
use request::{PreparedStatement, Request};
use romedb::{
    CancellationToken, Connection, Database, Parameters, RequestBudget, TransactionState,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fmt,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc, Mutex, RwLock, RwLockReadGuard, RwLockWriteGuard, TryLockError,
    },
    time::{Duration, Instant},
};

#[derive(Debug)]
pub struct Error {
    pub code: String,
    pub message: String,
}
pub type Result<T> = std::result::Result<T, Error>;
impl Error {
    pub fn new(code: &str, message: &str) -> Self {
        Self {
            code: code.into(),
            message: message.chars().take(2048).collect(),
        }
    }
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for Error {}
impl From<romedb::Error> for Error {
    fn from(error: romedb::Error) -> Self {
        Self::new(error.code(), &error.to_string())
    }
}
impl From<romedb::RequestError> for Error {
    fn from(error: romedb::RequestError) -> Self {
        Self::new(&error.code, &error.message)
    }
}
impl From<std::io::Error> for Error {
    fn from(_: std::io::Error) -> Self {
        Self::new("RDB_STORAGE", "service filesystem operation failed")
    }
}
impl From<serde_json::Error> for Error {
    fn from(_: serde_json::Error) -> Self {
        Self::new("RDB_PROTOCOL", "service JSON conversion failed")
    }
}

pub struct DatabaseService {
    database: Database,
    database_id: String,
    publication: Mutex<Publication>,
    schema: RwLock<()>,
    schema_changes_waiting: AtomicUsize,
    admission: Arc<Admission>,
    idle: IdleConnections,
    fenced: Arc<AtomicBool>,
    path: PathBuf,
    folder: PathBuf,
    export: Mutex<()>,
    stopping: CancellationToken,
    request_timeout: Duration,
}

/// A database file copied at one sequence, open for reading and without a name.
pub struct FileDownload {
    pub file: std::fs::File,
    pub bytes: u64,
    pub sequence: u64,
    pub database_id: String,
}

/// Request connections kept open for the next request. Opening one costs more than a
/// short statement: it registers every function, checks the catalog, and on its first
/// transaction creates and syncs the connection's own temporary database.
type IdleConnections = Arc<Mutex<Vec<Connection>>>;

struct Publication {
    connection: Connection,
    sequence: u64,
}

impl DatabaseService {
    pub fn create(path: &Path) -> Result<Self> {
        Self::create_with_id(path, &uuid::Uuid::new_v4().to_string())
    }

    pub fn create_with_id(path: &Path, database_id: &str) -> Result<Self> {
        if !path.is_absolute() {
            return Err(Error::new(
                "RDB_VALIDATION",
                "service creation requires an absolute path",
            ));
        }
        let mut sidecars = Vec::new();
        for suffix in ["-wal", "-shm", "-log", "-journal"] {
            let mut name = path.as_os_str().to_os_string();
            name.push(suffix);
            sidecars.push(std::path::PathBuf::from(name));
        }
        sidecars.push(path.with_extension("db-log"));
        for sidecar in sidecars {
            match std::fs::symlink_metadata(sidecar) {
                Ok(_) => {
                    return Err(Error::new(
                        "RDB_CONFLICT",
                        "database sidecar exists; recover it before creating a file",
                    ))
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
        }
        private::create_new(path, false)?.sync_all()?;
        let database = Database::create_mvcc(
            path.to_str()
                .ok_or_else(|| Error::new("RDB_VALIDATION", "database path must be UTF-8"))?,
        )?;
        let service = Self::initialize(database, database_id, path)?;
        private::sync_folder(path.parent().ok_or_else(|| {
            Error::new(
                "RDB_VALIDATION",
                "database path requires a parent directory",
            )
        })?)?;
        Ok(service)
    }

    pub fn open(path: &Path) -> Result<Self> {
        Self::initialize(
            Self::open_database(path)?,
            &uuid::Uuid::new_v4().to_string(),
            path,
        )
    }

    pub fn open_with_id(path: &Path, database_id: &str) -> Result<Self> {
        let service = Self::initialize(Self::open_database(path)?, database_id, path)?;
        if service.database_id != database_id {
            return Err(Error::new(
                "RDB_CONFLICT",
                "database file holds another database's identity; it was copied or renamed",
            ));
        }
        Ok(service)
    }

    fn open_database(path: &Path) -> Result<Database> {
        let metadata = std::fs::symlink_metadata(path).map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                Error::new(
                    "RDB_NOT_FOUND",
                    "service requires an existing database file",
                )
            } else {
                error.into()
            }
        })?;
        #[cfg(unix)]
        let one_link = std::os::unix::fs::MetadataExt::nlink(&metadata) == 1;
        #[cfg(not(unix))]
        let one_link = !metadata.is_file() || private::has_one_name(path)?;
        if !metadata.is_file() || !one_link {
            return Err(Error::new(
                "RDB_VALIDATION",
                "service requires a regular database file with one link; use its original path",
            ));
        }
        Ok(Database::open_mvcc(path.to_str().ok_or_else(|| {
            Error::new("RDB_VALIDATION", "database path must be UTF-8")
        })?)?)
    }

    fn initialize(database: Database, database_id: &str, path: &Path) -> Result<Self> {
        let path = std::path::absolute(path)?;
        let folder = path
            .parent()
            .ok_or_else(|| {
                Error::new(
                    "RDB_VALIDATION",
                    "database path requires a parent directory",
                )
            })?
            .to_path_buf();
        let connection = database.connect()?;
        let catalog = connection.initialize_service_catalog(database_id)?;
        Ok(Self {
            database,
            database_id: catalog.database_id,
            publication: Mutex::new(Publication {
                connection,
                sequence: catalog.sequence,
            }),
            schema: RwLock::new(()),
            schema_changes_waiting: AtomicUsize::new(0),
            admission: Arc::default(),
            idle: Arc::default(),
            fenced: Arc::default(),
            path,
            folder,
            export: Mutex::new(()),
            stopping: CancellationToken::new(),
            request_timeout: DEFAULT_REQUEST_TIMEOUT,
        })
    }

    /// How long one request may wait and run before it is cancelled.
    pub fn with_request_timeout(mut self, timeout: Duration) -> Self {
        self.request_timeout = timeout;
        self
    }

    fn deadline(&self) -> Instant {
        Instant::now() + self.request_timeout
    }

    pub fn info(&self) -> Result<Value> {
        let deadline = self.deadline();
        self.check_fence()?;
        let _permit = self.admission.acquire(deadline, 1)?;
        let publication = self.lock_before(deadline, || self.publication.try_lock())?;
        Ok(
            json!({"id":self.database_id,"sequence":publication.sequence,"serviceVersion":1,"engineVersion":romedb::VERSION,"journalMode":"mvcc",
            "capabilities":{"readVersion":2,"atomicWrites":true,"replayWindow":64,"exactSequenceCondition":true,"metadata":true,"checkedWork":true,"foreignKeys":true},
            "limits":{"maxRequestBytes":romedb::MAX_REQUEST_BYTES,"maxStatements":romedb::MAX_REQUEST_STATEMENTS,"maxRows":romedb::MAX_RESULT_ROWS,"maxResultBytes":romedb::MAX_RESULT_BYTES,"maxResponseBytes":romedb::MAX_RESPONSE_BYTES,"activeRequests":ACTIVE_SLOTS,"queuedRequests":QUEUED_SLOTS,"connections":5,"executionTimeoutMs":self.request_timeout.as_millis() as u64}}),
        )
    }

    pub fn read(&self, body: &str) -> Result<String> {
        self.read_with_result_limits(body, romedb::RequestResultLimits::EARLIER)
    }

    pub fn read_with_result_limits(
        &self,
        body: &str,
        limits: romedb::RequestResultLimits,
    ) -> Result<String> {
        self.read_until_cancelled(body, limits, &CancellationToken::new())
    }

    pub(crate) fn read_until_cancelled(
        &self,
        body: &str,
        limits: romedb::RequestResultLimits,
        cancellation: &CancellationToken,
    ) -> Result<String> {
        let started = self.deadline();
        self.check_fence()?;
        let mut request = Request::parse_from_owner(body, true)?;
        request.result_limits = limits;
        let statements = request.prepare(true)?;
        let _permit = self.admission.acquire(started, request_slots(body.len()))?;
        let _schema = self.shared_schema(started)?;
        self.check_fence()?;
        let scope = self.connection()?;
        scope.begin(false)?;
        let operation = (|| {
            let sequence = scope.connection().service_catalog()?.sequence;
            if request.after_sequence > sequence {
                return Err(Error::new(
                    "RDB_CONFLICT",
                    "requested sequence is ahead of this database",
                ));
            }
            let mut budget = request.budget()?;
            let results = execute(
                scope.connection(),
                &statements,
                &mut budget,
                &cancellation.until(started),
            )?;
            Ok(serde_json::to_string(
                &json!({"readVersion":2,"requestId":request.request_id,"sequence":sequence,"results":results,"executionWork":budget}),
            )?)
        })();
        scope.rollback()?;
        operation
    }

    /// Copy the database into a new file at the current sequence. Reads,
    /// writes and schema changes continue. The copy is built beside the
    /// database file and has no name when returned.
    pub fn export_file(&self, options: &romedb::FileExportOptions) -> Result<FileDownload> {
        let (export, sequence) = self
            .copy(|database| database.start_file_snapshot(&self.folder, options, &self.stopping))?;
        Ok(FileDownload {
            file: export.file,
            bytes: export.bytes,
            sequence,
            database_id: self.database_id.clone(),
        })
    }

    /// Copy this database into a new file at `destination`.
    pub fn copy_to(&self, destination: &Path, options: &romedb::FileExportOptions) -> Result<u64> {
        let (export, _) =
            self.copy(|database| database.start_file_export(destination, options, &self.stopping))?;
        Ok(export.bytes)
    }

    fn copy(
        &self,
        start: impl FnOnce(&romedb::Database) -> romedb::Result<romedb::PendingFileExport>,
    ) -> Result<(romedb::FileExport, u64)> {
        let started = self.deadline();
        self.check_fence()?;
        if self.stopping.is_cancelled() {
            return Err(Error::new("RDB_CLOSED", "service is stopping"));
        }
        let _export = match self.export.try_lock() {
            Ok(guard) => guard,
            Err(TryLockError::WouldBlock) => {
                return Err(Error::new(
                    "RDB_BUSY",
                    "this database is already being exported; retry when it finishes",
                ))
            }
            Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
        };
        let (pending, sequence) = {
            let publication = self.lock_before(started, || self.publication.try_lock())?;
            (start(&self.database)?, publication.sequence)
        };
        Ok((pending.finish()?, sequence))
    }

    pub fn query(&self, body: &str) -> Result<String> {
        self.query_with_result_limits(body, romedb::RequestResultLimits::EARLIER)
    }

    pub fn query_with_result_limits(
        &self,
        body: &str,
        limits: romedb::RequestResultLimits,
    ) -> Result<String> {
        self.query_until_cancelled(body, limits, &CancellationToken::new())
    }

    pub(crate) fn query_until_cancelled(
        &self,
        body: &str,
        limits: romedb::RequestResultLimits,
        cancellation: &CancellationToken,
    ) -> Result<String> {
        self.query_with_access(body, limits, false, cancellation)
    }

    /// The folder beside the database that holds the bytes of its files.
    pub fn files_folder(&self) -> PathBuf {
        let mut name = self.path.as_os_str().to_os_string();
        name.push(".files");
        PathBuf::from(name)
    }

    /// Runs statements the service wrote itself as one more write request of the
    /// database, with host access. Returns the result of each statement.
    pub(crate) fn host_query(&self, statements: &[Value]) -> Result<Vec<Value>> {
        let mut outcome = Err(Error::new("RDB_BUSY", "host request did not run"));
        for _ in 0..HOST_QUERY_ATTEMPTS {
            let sequence = self
                .lock_before(self.deadline(), || self.publication.try_lock())?
                .sequence;
            let body = json!({
                "requestId": format!("files-{}", uuid::Uuid::new_v4().simple()),
                "afterSequence": sequence,
                "statements": statements,
            })
            .to_string();
            let mut reply: Value = serde_json::from_str(&self.query_with_access(
                &body,
                romedb::RequestResultLimits::EARLIER,
                true,
                &CancellationToken::new(),
            )?)?;
            let error = &reply["error"];
            if error.is_null() {
                return match reply["results"].take() {
                    Value::Array(results) => Ok(results),
                    _ => Err(Error::new(
                        "RDB_STORAGE",
                        "host request returned no results",
                    )),
                };
            }
            let code = error["code"].as_str().unwrap_or("RDB_STORAGE");
            outcome = Err(Error::new(code, error["message"].as_str().unwrap_or(code)));
            if !matches!(
                code,
                "RDB_WRITE_CONFLICT" | "RDB_BUSY_SNAPSHOT" | "RDB_BUSY" | "RDB_CONFLICT"
            ) {
                break;
            }
        }
        outcome
    }

    /// Reads for the service itself at one point in time, like a customer read.
    pub(crate) fn host_read<T>(&self, read: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        let started = self.deadline();
        self.check_fence()?;
        let _permit = self.admission.acquire(started, 1)?;
        let _schema = self.shared_schema(started)?;
        self.check_fence()?;
        let scope = self.connection()?;
        scope.begin(false)?;
        let outcome = read(scope.connection());
        scope.rollback()?;
        outcome
    }

    fn query_with_access(
        &self,
        body: &str,
        limits: romedb::RequestResultLimits,
        host: bool,
        cancellation: &CancellationToken,
    ) -> Result<String> {
        let started = self.deadline();
        let token = cancellation.until(started);
        self.check_fence()?;
        let mut request = Request::parse_from_owner(body, false)?;
        request.result_limits = limits;
        let hash = format!("{:x}", Sha256::digest(body.as_bytes()));
        let statements = request.prepare(false).map_err(Into::into);
        let schema_change = statements.as_ref().map_or(true, |s| {
            s.iter()
                .any(|s| s.kind == romedb::RequestStatementKind::Schema)
        });
        let _permit = self.admission.acquire(started, request_slots(body.len()))?;
        if !schema_change {
            let _schema = self.shared_schema(started)?;
            if let Some(reply) =
                self.query_locked(&request, &hash, &statements, started, &token, false, host)?
            {
                return Ok(reply);
            }
        }
        let _schema = self.exclusive_schema(started)?;
        let outcome = self.query_locked(&request, &hash, &statements, started, &token, true, host);
        // A schema change can also be a temporary table or view, which belongs to the
        // connection that made it and must not reach a later request.
        self.close_idle_connections();
        Ok(outcome?.expect("an exclusive transaction never asks for another exclusive retry"))
    }

    #[allow(clippy::too_many_arguments)]
    fn query_locked(
        &self,
        request: &Request,
        hash: &str,
        statements: &Result<Vec<PreparedStatement>>,
        deadline: Instant,
        token: &CancellationToken,
        schema_change: bool,
        host: bool,
    ) -> Result<Option<String>> {
        self.check_fence()?;
        {
            let mut publication = self.lock_before(deadline, || self.publication.try_lock())?;
            if let Some(reply) = self.replay(&publication, request, hash)? {
                return Ok(Some(reply));
            }
            check_position(request, publication.sequence)?;
            if request
                .if_sequence
                .is_some_and(|expected| expected != publication.sequence)
            {
                return self
                    .failure(
                        &mut publication,
                        request,
                        hash,
                        &Error::new("RDB_CONFLICT", "sequence changed; refresh before saving"),
                        request.budget()?,
                    )
                    .map(Some);
            }
        }
        let statements = match statements {
            Ok(statements) => statements,
            Err(error) => {
                let mut publication = self.lock_before(deadline, || self.publication.try_lock())?;
                if let Some(reply) = self.replay(&publication, request, hash)? {
                    return Ok(Some(reply));
                }
                check_position(request, publication.sequence)?;
                return self
                    .failure(&mut publication, request, hash, error, request.budget()?)
                    .map(Some);
            }
        };
        let mut budget = request.budget()?;
        let conflict_wait_ends = deadline.min(Instant::now() + WRITE_CONFLICT_WAIT);
        let mut attempts = 0;
        while attempts < 16 {
            budget = request.budget()?;
            self.check_fence()?;
            // Other requests published during each earlier attempt. This one now keeps them
            // from publishing until it is done. `scope` is declared later, so it ends first.
            let held_publication = if attempts >= OPEN_ATTEMPTS {
                Some(self.lock_before(deadline, || self.publication.try_lock())?)
            } else {
                None
            };
            let scope = self.connection()?;
            scope.connection().set_host_access(host);
            scope.begin(schema_change)?;
            let snapshot = scope.connection().service_catalog()?.sequence;
            let result =
                scope
                    .connection()
                    .execute_request_statements(statements, &mut budget, token);
            if !schema_change
                && result
                    .as_ref()
                    .is_err_and(romedb::Error::requires_exclusive_transaction)
            {
                scope.rollback()?;
                return Ok(None);
            }
            // Another request holds a row that this one writes. It commits or rolls back
            // within its own attempt, so this request runs again after it. Publishing the
            // failure instead would be a commit of its own, which makes every request
            // beside it run again, the one that holds the row too.
            if !schema_change
                && result
                    .as_ref()
                    .is_err_and(|error| error.code() == "RDB_WRITE_CONFLICT")
                && Instant::now() < conflict_wait_ends
            {
                scope.rollback()?;
                drop(scope);
                drop(held_publication);
                std::thread::sleep(WRITE_CONFLICT_PAUSE);
                continue;
            }
            let result = result.map_err(Error::from);
            let mut publication = match held_publication {
                Some(publication) => publication,
                None => self.lock_before(deadline, || self.publication.try_lock())?,
            };
            if let Some(reply) = self.replay(&publication, request, hash)? {
                scope.rollback()?;
                return Ok(Some(reply));
            }
            check_position(request, publication.sequence)?;
            if request
                .if_sequence
                .is_some_and(|expected| expected != publication.sequence)
            {
                scope.rollback()?;
                return self
                    .failure(
                        &mut publication,
                        request,
                        hash,
                        &Error::new("RDB_CONFLICT", "sequence changed; refresh before saving"),
                        budget,
                    )
                    .map(Some);
            }
            let results = match result {
                Ok(results) => results,
                Err(error) => {
                    scope.rollback()?;
                    return self
                        .failure(&mut publication, request, hash, &error, budget)
                        .map(Some);
                }
            };
            if snapshot != publication.sequence {
                scope.rollback()?;
                attempts += 1;
                continue;
            }
            let response = serde_json::to_string(
                &json!({"requestId":request.request_id,"sequence":publication.sequence+1,"results":results,"executionWork":budget}),
            )?;
            if scope
                .connection()
                .publish_service_receipt(publication.sequence, &request.request_id, hash, &response)
                .is_err()
            {
                scope.rollback()?;
                return Err(self.fence());
            }
            if let Err(error) = scope.commit() {
                if matches!(
                    error.code.as_str(),
                    "RDB_WRITE_CONFLICT" | "RDB_BUSY_SNAPSHOT" | "RDB_BUSY"
                ) {
                    scope.rollback()?;
                    return self
                        .failure(&mut publication, request, hash, &error, budget)
                        .map(Some);
                }
                return Err(self.fence());
            }
            publication.sequence += 1;
            return Ok(Some(response));
        }
        let mut publication = self.lock_before(deadline, || self.publication.try_lock())?;
        if let Some(reply) = self.replay(&publication, request, hash)? {
            return Ok(Some(reply));
        }
        check_position(request, publication.sequence)?;
        self.failure(
            &mut publication,
            request,
            hash,
            &Error::new(
                "RDB_WRITE_CONFLICT",
                "publication changed during the bounded retry attempts",
            ),
            budget,
        )
        .map(Some)
    }

    fn replay(
        &self,
        publication: &Publication,
        request: &Request,
        hash: &str,
    ) -> Result<Option<String>> {
        match publication.connection.service_receipt(&request.request_id) {
            Ok(Some(receipt))
                if receipt.request_hash == hash && receipt.sequence <= publication.sequence =>
            {
                Ok(Some(receipt.response))
            }
            Ok(Some(_)) => Err(Error::new(
                "RDB_CONFLICT",
                "request ID was reused with a different body",
            )),
            Ok(None) => Ok(None),
            Err(_) => Err(self.fence()),
        }
    }

    fn failure(
        &self,
        publication: &mut Publication,
        request: &Request,
        hash: &str,
        error: &Error,
        budget: RequestBudget,
    ) -> Result<String> {
        if matches!(error.code.as_str(), "RDB_ROLLBACK" | "RDB_STORAGE") {
            return Err(self.fence());
        }
        let response = serde_json::to_string(
            &json!({"requestId":request.request_id,"sequence":publication.sequence+1,"error":{"code":error.code,"message":error.message},"executionWork":budget}),
        )?;
        if publication
            .connection
            .execute("BEGIN CONCURRENT", &Parameters::new())
            .is_err()
        {
            return Err(self.fence());
        }
        let outcome = publication
            .connection
            .publish_service_receipt(publication.sequence, &request.request_id, hash, &response)
            .and_then(|()| {
                publication
                    .connection
                    .execute("COMMIT", &Parameters::new())
                    .map(|_| ())
            });
        if outcome.is_err() {
            let _ = publication
                .connection
                .execute("ROLLBACK", &Parameters::new());
            return Err(self.fence());
        }
        publication.sequence += 1;
        Ok(response)
    }

    fn connection(&self) -> Result<Scope> {
        let idle = self
            .idle
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .pop();
        let connection = match idle {
            Some(connection) => connection,
            None => self.open_connection()?,
        };
        connection.forget_previous_request();
        Ok(Scope {
            connection: Some(connection),
            idle: self.idle.clone(),
            fenced: self.fenced.clone(),
        })
    }

    fn open_connection(&self) -> Result<Connection> {
        let connection = self
            .database
            .connect()?
            .with_write_buffer_limits(romedb::ResultLimits {
                max_rows: 10_000,
                max_payload_bytes: 64 * 1024 * 1024,
            });
        connection.execute("PRAGMA foreign_keys=ON", &Parameters::new())?;
        Ok(connection)
    }

    fn close_idle_connections(&self) {
        let idle = std::mem::take(
            &mut *self
                .idle
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
        );
        drop(idle);
    }

    fn check_fence(&self) -> Result<()> {
        if self.fenced.load(Ordering::SeqCst) {
            Err(self.fence())
        } else {
            Ok(())
        }
    }

    fn shared_schema(&self, deadline: Instant) -> Result<RwLockReadGuard<'_, ()>> {
        self.lock_before(deadline, || {
            if self.schema_changes_waiting.load(Ordering::SeqCst) > 0 {
                return Err(TryLockError::WouldBlock);
            }
            self.schema.try_read()
        })
    }

    fn exclusive_schema(&self, deadline: Instant) -> Result<RwLockWriteGuard<'_, ()>> {
        self.schema_changes_waiting.fetch_add(1, Ordering::SeqCst);
        let schema = self.lock_before(deadline, || self.schema.try_write());
        self.schema_changes_waiting.fetch_sub(1, Ordering::SeqCst);
        schema
    }

    fn lock_before<T>(
        &self,
        deadline: Instant,
        mut acquire: impl FnMut() -> std::result::Result<T, TryLockError<T>>,
    ) -> Result<T> {
        loop {
            self.check_fence()?;
            if Instant::now() >= deadline {
                return Err(Error::new(
                    "RDB_CANCELLED",
                    "request deadline expired waiting for a service lock",
                ));
            }
            match acquire() {
                Ok(value) => return Ok(value),
                Err(TryLockError::Poisoned(_)) => return Err(self.fence()),
                Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(2)),
            }
        }
    }
    fn fence(&self) -> Error {
        self.fenced.store(true, Ordering::SeqCst);
        Error::new(
            "RDB_STORAGE",
            "service outcome is uncertain; stop and recover the database before continuing",
        )
    }
    pub fn begin_shutdown(&self) {
        self.admission.stop();
        self.stopping.cancel();
    }

    pub fn checkpoint_for_shutdown(&self) -> Result<()> {
        if self.fenced.load(Ordering::SeqCst) {
            return Ok(());
        }
        let deadline = Instant::now() + SHUTDOWN_CHECKPOINT_WAIT;
        let _schema = self.exclusive_schema(deadline)?;
        let _publication = self.lock_before(deadline, || self.publication.try_lock())?;
        self.close_idle_connections();
        let connection = self.database.connect()?;
        let result = connection.execute("PRAGMA wal_checkpoint(TRUNCATE)", &Parameters::new())?;
        if result.rows.first().and_then(|row| row.first()) != Some(&romedb::Value::Integer(0)) {
            return Err(Error::new(
                "RDB_BUSY",
                "shutdown checkpoint did not complete; the log is replayed on the next open",
            ));
        }
        Ok(())
    }
}

/// Idle connections kept at most: one for each request that can run at a time.
const MOST_IDLE_CONNECTIONS: usize = ACTIVE_SLOTS;

struct Scope {
    /// Present until the scope is dropped.
    connection: Option<Connection>,
    idle: IdleConnections,
    fenced: Arc<AtomicBool>,
}
impl Scope {
    fn connection(&self) -> &Connection {
        self.connection
            .as_ref()
            .expect("a scope holds its connection until it is dropped")
    }
    fn begin(&self, schema_change: bool) -> Result<()> {
        self.connection().execute(
            if schema_change {
                "BEGIN IMMEDIATE"
            } else {
                "BEGIN CONCURRENT"
            },
            &Parameters::new(),
        )?;
        Ok(())
    }
    fn commit(&self) -> Result<()> {
        self.connection().execute("COMMIT", &Parameters::new())?;
        Ok(())
    }
    fn rollback(&self) -> Result<()> {
        if self.connection().transaction_state() == TransactionState::Active
            && self
                .connection()
                .execute("ROLLBACK", &Parameters::new())
                .is_err()
        {
            self.fenced.store(true, Ordering::SeqCst);
            return Err(Error::new(
                "RDB_STORAGE",
                "request rollback could not be confirmed",
            ));
        }
        Ok(())
    }
}
impl Drop for Scope {
    fn drop(&mut self) {
        if let Err(error) = self.rollback() {
            eprintln!("romedb-service: {}: {}", error.code, error.message);
            return;
        }
        if std::thread::panicking() || self.fenced.load(Ordering::SeqCst) {
            return;
        }
        let mut idle = self
            .idle
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if idle.len() < MOST_IDLE_CONNECTIONS {
            idle.extend(self.connection.take());
        }
    }
}

const SHUTDOWN_CHECKPOINT_WAIT: Duration = Duration::from_secs(30);
pub const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
const HOST_QUERY_ATTEMPTS: usize = 4;
/// How long a write waits for the write that holds one of its rows, and the pause between
/// two attempts. After it the conflict is the request's answer.
const WRITE_CONFLICT_WAIT: Duration = Duration::from_secs(5);
const WRITE_CONFLICT_PAUSE: Duration = Duration::from_millis(2);
/// Attempts of a write that let other requests publish. It keeps them out in later ones.
const OPEN_ATTEMPTS: usize = 4;

fn check_position(request: &Request, sequence: u64) -> Result<()> {
    if sequence > request::MAX_SEQUENCE {
        return Err(Error::new("RDB_LIMIT", "publication sequence is exhausted"));
    }
    if request.after_sequence > sequence || sequence - request.after_sequence >= 64 {
        return Err(Error::new(
            "RDB_CONFLICT",
            "request retry window expired or is ahead of the database; reconcile the saved request",
        ));
    }
    Ok(())
}

fn execute(
    connection: &Connection,
    statements: &[PreparedStatement],
    budget: &mut RequestBudget,
    token: &CancellationToken,
) -> Result<Vec<Value>> {
    Ok(connection.execute_request_statements(statements, budget, token)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn execution_deadline_interrupts_engine_work_and_connection_remains_usable() {
        let directory = tempfile::tempdir().unwrap();
        let service = DatabaseService::create(&directory.path().join("app.romedb")).unwrap();
        let request = Request::parse(
            &json!({"readVersion":2,"requestId":"deadline-probe","afterSequence":0,"statements":[{"sql":"WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM n WHERE x<1000000000) SELECT sum(x) FROM n"}]}).to_string(),
            true,
        ).unwrap();
        let statements = request.prepare(true).unwrap();
        let scope = service.connection().unwrap();
        scope.begin(false).unwrap();
        let started = Instant::now();
        let error = execute(
            scope.connection(),
            &statements,
            &mut request.budget().unwrap(),
            &CancellationToken::with_deadline(started + Duration::from_millis(20)),
        )
        .unwrap_err();
        assert_eq!(error.code, "RDB_CANCELLED");
        assert!(started.elapsed() < Duration::from_secs(2));
        scope.rollback().unwrap();
        scope
            .connection()
            .execute("SELECT 1", &Parameters::new())
            .unwrap();
        assert_eq!(service.info().unwrap()["sequence"], 0);
    }

    #[test]
    fn requests_reuse_a_connection_that_keeps_nothing_of_the_request_before() {
        let directory = tempfile::tempdir().unwrap();
        let service = DatabaseService::create(&directory.path().join("app.romedb")).unwrap();
        let idle = || service.idle.lock().unwrap().len();
        let write = |id: &str, after: u64, sql: &str| {
            let reply = service
                .query(
                    &json!({"requestId":id,"afterSequence":after,"statements":[{"sql":sql}]})
                        .to_string(),
                )
                .unwrap();
            serde_json::from_str::<Value>(&reply).unwrap()
        };
        let read = |id: &str, sql: &str| {
            let reply = service.read(&json!({"readVersion":2,"requestId":id,"afterSequence":0,"statements":[{"sql":sql}]}).to_string());
            reply.map(|reply| serde_json::from_str::<Value>(&reply).unwrap())
        };
        write("table", 0, "CREATE TABLE rows (id INTEGER PRIMARY KEY)");
        assert_eq!(idle(), 0, "a schema change closes the idle connections");
        let reply = write("insert", 1, "INSERT INTO rows VALUES (41)");
        assert!(reply["error"].is_null(), "{reply}");
        assert_eq!(idle(), 1);

        let fresh = service.open_connection().unwrap();
        let counters = "SELECT last_insert_rowid(), changes(), total_changes()";
        let expected = fresh.execute(counters, &Parameters::new()).unwrap().rows;
        let scope = service.connection().unwrap();
        assert_eq!(idle(), 0, "the kept connection is in use");
        let reused = scope.connection().execute(counters, &Parameters::new());
        assert_eq!(reused.unwrap().rows, expected);
        scope.connection().set_host_access(true);
        scope.begin(false).unwrap();
        drop(scope);
        let scope = service.connection().unwrap();
        assert!(!scope.connection().host_access());
        assert_eq!(
            scope.connection().transaction_state(),
            TransactionState::Autocommit
        );
        drop(scope);

        assert!(read("bad", "SELECT nothing FROM nowhere").is_err());
        assert!(read("good", "SELECT id FROM rows").is_ok());
        assert_eq!(idle(), 1);
        service.checkpoint_for_shutdown().unwrap();
        assert_eq!(idle(), 0);
    }

    #[test]
    fn service_lock_waits_obey_the_request_deadline() {
        let directory = tempfile::tempdir().unwrap();
        let service = DatabaseService::create(&directory.path().join("app.romedb")).unwrap();
        let publication = service.publication.lock().unwrap();
        let started = Instant::now();
        let error = service
            .lock_before(started + Duration::from_millis(20), || {
                service.publication.try_lock()
            })
            .err()
            .unwrap();
        assert_eq!(error.code, "RDB_CANCELLED");
        assert!(started.elapsed() < Duration::from_secs(1));
        drop(publication);
        assert_eq!(service.info().unwrap()["sequence"], 0);
    }

    #[test]
    fn readers_keep_their_snapshot_during_writes_and_block_schema_changes() {
        let directory = tempfile::tempdir().unwrap();
        let service =
            Arc::new(DatabaseService::create(&directory.path().join("app.romedb")).unwrap());
        service.query(&json!({"requestId":"setup","afterSequence":0,"statements":[{"sql":"CREATE TABLE rows (id INTEGER PRIMARY KEY,n INTEGER)"},{"sql":"INSERT INTO rows VALUES(1,0)"}]}).to_string()).unwrap();
        let reader = service.schema.read().unwrap();
        let scope = service.connection().unwrap();
        scope.begin(false).unwrap();
        assert_eq!(
            scope
                .connection()
                .execute("SELECT n FROM rows", &Parameters::new())
                .unwrap()
                .rows,
            vec![vec![romedb::Value::Integer(0)]]
        );
        let writer = {
            let service = service.clone();
            std::thread::spawn(move || {
                service.query(&json!({"requestId":"write","afterSequence":1,"statements":[{"sql":"UPDATE rows SET n=1 WHERE id=1"}]}).to_string()).unwrap()
            })
        };
        let reply: Value = serde_json::from_str(&writer.join().unwrap()).unwrap();
        assert!(reply["error"].is_null(), "{reply}");
        assert_eq!(
            scope
                .connection()
                .execute("SELECT n FROM rows", &Parameters::new())
                .unwrap()
                .rows,
            vec![vec![romedb::Value::Integer(0)]]
        );
        assert_eq!(scope.connection().service_catalog().unwrap().sequence, 1);
        let (finished, result) = std::sync::mpsc::channel();
        let schema = {
            let service = service.clone();
            std::thread::spawn(move || {
                finished.send(service.query(&json!({"requestId":"schema","afterSequence":2,"statements":[{"sql":"ALTER TABLE rows ADD COLUMN added INTEGER DEFAULT 7"}]}).to_string())).unwrap()
            })
        };
        let deadline = Instant::now() + Duration::from_secs(2);
        while service.admission.counts().0 == 0 {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(result.try_recv().is_err());
        scope.rollback().unwrap();
        drop(scope);
        drop(reader);
        let reply: Value = serde_json::from_str(
            &result
                .recv_timeout(Duration::from_secs(2))
                .unwrap()
                .unwrap(),
        )
        .unwrap();
        assert!(reply["error"].is_null(), "{reply}");
        schema.join().unwrap();
        assert_eq!(service.info().unwrap()["sequence"], 3);
    }

    fn log_bytes(path: &Path) -> u64 {
        std::fs::metadata(path.with_extension("db-log"))
            .map(|metadata| metadata.len())
            .unwrap_or(0)
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_clean_stop_checkpoints_the_log_into_the_database_file() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("app.romedb");
        let service = Arc::new(DatabaseService::create(&path).unwrap());
        let body = json!({"requestId":"write","afterSequence":0,"statements":[{"sql":"CREATE TABLE docs;"},{"sql":"INSERT INTO docs {id:docs:p1,n:1}"}]}).to_string();
        let reply: Value = serde_json::from_str(&service.query(&body).unwrap()).unwrap();
        assert!(reply["error"].is_null(), "{reply}");
        assert!(
            log_bytes(&path) > 0,
            "the write should be in the MVCC log before stop"
        );
        let authorization =
            crate::http::Token::load_or_create(&directory.path().join("token")).unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        tokio::time::timeout(
            Duration::from_secs(5),
            crate::http::serve(listener, service.clone(), authorization, async {}),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(
            log_bytes(&path),
            0,
            "a clean stop must leave nothing to replay"
        );
        drop(service);
        let service = DatabaseService::open(&path).unwrap();
        assert_eq!(service.info().unwrap()["sequence"], 1);
        let mut read: Value = serde_json::from_str(&json!({"requestId":"read","afterSequence":0,"statements":[{"sql":"SELECT n FROM docs"}]}).to_string()).unwrap();
        read["readVersion"] = json!(2);
        let rows: Value = serde_json::from_str(&service.read(&read.to_string()).unwrap()).unwrap();
        assert!(rows.to_string().contains("1"), "{rows}");
    }

    #[test]
    fn a_fenced_service_skips_the_shutdown_checkpoint() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("app.romedb");
        let service = DatabaseService::create(&path).unwrap();
        let body = json!({"requestId":"write","afterSequence":0,"statements":[{"sql":"CREATE TABLE docs;"}]}).to_string();
        service.query(&body).unwrap();
        let before = log_bytes(&path);
        service.fence();
        service.checkpoint_for_shutdown().unwrap();
        assert_eq!(
            log_bytes(&path),
            before,
            "an uncertain service must not be checkpointed"
        );
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn shutdown_waits_for_admitted_work_after_the_client_disconnects() {
        use std::io::Write;
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("app.romedb");
        let service = Arc::new(DatabaseService::create(&path).unwrap());
        let token_path = directory.path().join("token");
        let authorization = crate::http::Token::load_or_create(&token_path).unwrap();
        let token = std::fs::read_to_string(&token_path).unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (locked, lock_ready) = std::sync::mpsc::channel();
        let (release, released) = std::sync::mpsc::channel();
        let owner = {
            let service = service.clone();
            std::thread::spawn(move || {
                let _publication = service.publication.lock().unwrap();
                locked.send(()).unwrap();
                let _ = released.recv_timeout(Duration::from_secs(5));
            })
        };
        lock_ready.recv_timeout(Duration::from_secs(2)).unwrap();
        let (stop, stopped) = tokio::sync::oneshot::channel();
        let mut server = tokio::spawn(crate::http::serve(
            listener,
            service.clone(),
            authorization,
            async {
                let _ = stopped.await;
            },
        ));
        let body = json!({"requestId":"detached","afterSequence":0,"statements":[{"sql":"CREATE TABLE docs;"},{"sql":"INSERT INTO docs {id:docs:p1,n:1}"}]}).to_string();
        let mut socket = std::net::TcpStream::connect(address).unwrap();
        socket.write_all(format!("POST /v1/database/query HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",token.trim(),body.len()).as_bytes()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        while service.admission.counts().0 == 0 {
            assert!(Instant::now() < deadline);
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        drop(socket);
        tokio::time::sleep(Duration::from_millis(20)).await;
        stop.send(()).unwrap();
        assert!(
            tokio::time::timeout(Duration::from_millis(50), &mut server)
                .await
                .is_err(),
            "server returned while an admitted database job was still running"
        );
        release.send(()).unwrap();
        owner.join().unwrap();
        tokio::time::timeout(Duration::from_secs(3), server)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        drop(service);
        let service = DatabaseService::open(&path).unwrap();
        assert_eq!(service.info().unwrap()["sequence"], 1);
        let reply: Value = serde_json::from_str(&service.query(&body).unwrap()).unwrap();
        assert!(reply["error"].is_null(), "{reply}");
    }
}
