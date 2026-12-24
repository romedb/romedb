use crate::shared_reads::SharedWrite;
use crate::{Connection, Error, Parameters, QueryResult, Result, ResultLimits};
use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestStatementKind {
    Read,
    Info,
    Explain,
    Write,
    Schema,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestBudget {
    pub rows_read: u64,
    pub row_mutations: u64,
    pub vm_steps: u64,
    pub catalog_rows_read: u64,
    #[serde(skip)]
    max_reads: Option<u64>,
    #[serde(skip)]
    max_mutations: Option<u64>,
    #[serde(skip)]
    max_steps: Option<u64>,
    #[serde(skip)]
    max_catalog_reads: Option<u64>,
    #[serde(skip)]
    results: ResultLimits,
}

impl RequestBudget {
    pub fn new(max_reads: u64, max_mutations: u64, max_steps: u64) -> Result<Self> {
        if max_reads > 1_000_000 || max_mutations > 100_000 || max_steps > 10_000_000 {
            return Err(Error::Validation(
                "request work limit exceeds service ceiling".into(),
            ));
        }
        Ok(Self {
            max_catalog_reads: Some(1_000_000),
            ..Self::for_owner(&crate::RequestWorkLimits {
                rows_read: Some(max_reads),
                row_mutations: Some(max_mutations),
                vm_steps: Some(max_steps),
            })
        })
    }

    /// For a database that the caller runs: only the limits that the caller sets apply.
    /// Stop long work with the cancellation token or its deadline.
    pub fn for_owner(limits: &crate::RequestWorkLimits) -> Self {
        Self {
            rows_read: 0,
            row_mutations: 0,
            vm_steps: 0,
            catalog_rows_read: 0,
            max_reads: limits.rows_read,
            max_mutations: limits.row_mutations,
            max_steps: limits.vm_steps,
            max_catalog_reads: None,
            results: ResultLimits {
                max_rows: crate::MAX_RESULT_ROWS,
                max_payload_bytes: crate::MAX_RESULT_BYTES,
            },
        }
    }

    pub fn with_result_limits(mut self, limits: crate::RequestResultLimits) -> Self {
        let limits = crate::RequestResultLimits::declared(limits.rows, limits.bytes);
        self.results = ResultLimits {
            max_rows: limits.rows,
            max_payload_bytes: limits.bytes,
        };
        self
    }
}

type MakeBudget = fn(&crate::RequestWorkLimits) -> Result<RequestBudget>;

impl Connection {
    pub fn execute_atomic_request(
        &self,
        body: &str,
        token: &crate::CancellationToken,
    ) -> Result<String> {
        self.run_atomic_request(body, token, hosted_budget, None)
    }

    /// Like `execute_atomic_request`, but with `RequestBudget::for_owner`.
    pub fn execute_atomic_owner_request(
        &self,
        body: &str,
        token: &crate::CancellationToken,
    ) -> Result<String> {
        self.run_atomic_request(body, token, owner_budget, None)
    }

    /// `execute_atomic_owner_request` for a write, while other connections read.
    pub fn execute_atomic_owner_write_beside_reads(
        &self,
        body: &str,
        token: &crate::CancellationToken,
        reads: &crate::SharedReads,
    ) -> Result<String> {
        self.run_atomic_request(body, token, owner_budget, Some(reads))
    }

    /// The whole request runs on one grown stack, so its statements do not each
    /// map and unmap their own.
    fn run_atomic_request(
        &self,
        body: &str,
        token: &crate::CancellationToken,
        budget: MakeBudget,
        reads: Option<&crate::SharedReads>,
    ) -> Result<String> {
        crate::parser_stack(|| self.run_atomic_request_on_stack(body, token, budget, reads))
    }

    fn run_atomic_request_on_stack(
        &self,
        body: &str,
        token: &crate::CancellationToken,
        budget: MakeBudget,
        reads: Option<&crate::SharedReads>,
    ) -> Result<String> {
        if body.len() > crate::MAX_REQUEST_BYTES {
            return Err(Error::Limit("request exceeds 8 MiB".into()));
        }
        if self.transaction_state() != crate::TransactionState::Autocommit {
            return Err(Error::Unsupported(
                "managed atomic requests require an idle connection".into(),
            ));
        }
        let results_ready = std::cell::Cell::new(false);
        let write = SharedWrite::new(self, reads);
        let outcome = self.execute_request_in_savepoint(
            body,
            token,
            budget,
            |statements| write.before_statements(statements),
            || {
                results_ready.set(true);
                write.before_commit(self);
            },
        );
        let outcome = match outcome {
            Err(error) if results_ready.get() => Err(Error::Storage(format!(
                "atomic request publication was not confirmed: {error}"
            ))),
            outcome => outcome,
        };
        write.finish(self, (!self.has_unknown_outcome(&outcome)).then_some(1));
        outcome
    }

    /// `results_ready` is called once every statement has succeeded. In autocommit an
    /// error after that point comes from the commit.
    fn execute_request_in_savepoint(
        &self,
        body: &str,
        token: &crate::CancellationToken,
        budget: MakeBudget,
        before_statements: impl FnOnce(&[crate::PreparedRequestStatement<'_>]),
        results_ready: impl FnOnce(),
    ) -> Result<String> {
        self.with_request(body, token, budget, |statements, budget| {
            before_statements(statements);
            self.atomic(|| {
                let response = self.request_response(statements, budget, token)?;
                results_ready();
                Ok(response)
            })
        })
    }

    pub(crate) fn with_request<T>(
        &self,
        body: &str,
        token: &crate::CancellationToken,
        budget: MakeBudget,
        run: impl FnOnce(&[crate::PreparedRequestStatement<'_>], &mut RequestBudget) -> Result<T>,
    ) -> Result<T> {
        let mut request: AtomicRequest = crate::decode_wire_json(body)?;
        let statements =
            crate::request_wire::take_statements(self, &mut request.statements, request.read_only)?;
        let mut budget = budget(&request.work_limits.unwrap_or_default())?;
        self.with_cancellation(token, || run(&statements, &mut budget))
    }

    pub(crate) fn request_response(
        &self,
        statements: &[crate::PreparedRequestStatement<'_>],
        budget: &mut RequestBudget,
        token: &crate::CancellationToken,
    ) -> Result<String> {
        let results = self.execute_request_statements(statements, budget, token)?;
        Ok(serde_json::to_string(&serde_json::json!({
            "results":results,"executionWork":budget
        }))?)
    }

    /// Run several write requests in one transaction, so that one commit makes all
    /// of them durable. Each request keeps its own savepoint, limits and outcome,
    /// and sees the requests before it, as if they had run one after another. The limits
    /// are those of `RequestBudget::for_owner`.
    ///
    /// `None` means that nothing was applied and the caller must run the requests
    /// one at a time: one of them changes the schema, or one failed in a way that
    /// ended the shared transaction. An error means that the shared commit was not
    /// confirmed, so the outcome of every request is unknown.
    pub fn execute_atomic_owner_requests(
        &self,
        requests: &[(String, crate::CancellationToken)],
    ) -> Result<Option<Vec<Result<String>>>> {
        crate::parser_stack(|| self.execute_atomic_owner_requests_on_stack(requests, None))
    }

    /// `execute_atomic_owner_requests` while other connections read.
    pub fn execute_atomic_owner_writes_beside_reads(
        &self,
        requests: &[(String, crate::CancellationToken)],
        reads: &crate::SharedReads,
    ) -> Result<Option<Vec<Result<String>>>> {
        crate::parser_stack(|| self.execute_atomic_owner_requests_on_stack(requests, Some(reads)))
    }

    fn execute_atomic_owner_requests_on_stack(
        &self,
        requests: &[(String, crate::CancellationToken)],
        reads: Option<&crate::SharedReads>,
    ) -> Result<Option<Vec<Result<String>>>> {
        if self.transaction_state() != crate::TransactionState::Autocommit
            || !requests.iter().all(|(body, _)| only_changes_rows(body))
        {
            return Ok(None);
        }
        let ready_to_commit = std::cell::Cell::new(false);
        let write = SharedWrite::new(self, reads);
        let outcome = self.atomic(|| {
            let mut outcomes = Vec::with_capacity(requests.len());
            for (body, token) in requests {
                let outcome =
                    self.execute_request_in_savepoint(body, token, owner_budget, |_| (), || ());
                let undone_alone = self.transaction_state() == crate::TransactionState::Active
                    && !outcome
                        .as_ref()
                        .is_err_and(|error| matches!(error.code(), "RDB_STORAGE" | "RDB_ROLLBACK"));
                if !undone_alone {
                    return Err(Error::Unsupported(
                        "a request ended the shared transaction".into(),
                    ));
                }
                outcomes.push(outcome);
            }
            ready_to_commit.set(true);
            write.before_commit(self);
            Ok(outcomes)
        });
        let outcome = match outcome {
            Ok(outcomes) => Ok(Some(outcomes)),
            // A deferred foreign key is checked before anything is stored. Alone, only
            // the request that broke it fails.
            Err(error)
                if error.code() == "RDB_CONSTRAINT"
                    && self.transaction_state() == crate::TransactionState::Autocommit =>
            {
                Ok(None)
            }
            Err(error) if ready_to_commit.get() => Err(Error::Storage(format!(
                "publication of {} requests was not confirmed: {error}",
                requests.len()
            ))),
            Err(_) if self.transaction_state() == crate::TransactionState::Autocommit => Ok(None),
            Err(error) => Err(error),
        };
        let answered = |outcomes: &Option<Vec<_>>| outcomes.as_ref().map_or(0, Vec::len) as u64;
        write.finish(self, outcome.as_ref().ok().map(answered));
        outcome
    }

    pub fn execute_request_statements(
        &self,
        statements: &[crate::PreparedRequestStatement<'_>],
        budget: &mut RequestBudget,
        token: &crate::CancellationToken,
    ) -> Result<Vec<serde_json::Value>> {
        if self.transaction_state() != crate::TransactionState::Active {
            return Err(Error::Unsupported(
                "request batch requires an active transaction".into(),
            ));
        }
        if statements.is_empty() || statements.len() > crate::MAX_REQUEST_STATEMENTS {
            return Err(Error::Validation(
                "request requires 1..256 statements".into(),
            ));
        }
        let mut results = Vec::new();
        let mut bytes = 2usize;
        for statement in statements {
            let result = self.execute_classified(
                statement.kind,
                statement.sql,
                &statement.params,
                budget,
                token,
            )?;
            if result.affected < 0 {
                return Err(Error::Validation("negative affected count".into()));
            }
            let rows = result
                .rows
                .into_iter()
                .map(|row| {
                    row.into_iter()
                        .map(crate::Value::into_portable_value)
                        .collect::<Result<Vec<_>>>()
                })
                .collect::<Result<Vec<_>>>()?;
            let result = serde_json::json!({"columns":result.columns,"rows":rows,"affected":result.affected.to_string()});
            bytes += serde_json::to_vec(&result)?.len() + usize::from(!results.is_empty());
            if bytes > budget.results.max_payload_bytes {
                return Err(Error::Limit(format!(
                    "aggregate result JSON exceeds {} bytes",
                    budget.results.max_payload_bytes
                )));
            }
            results.push(result);
        }
        Ok(results)
    }

    pub fn request_statement_kind(sql: &str) -> Result<RequestStatementKind> {
        crate::parser_stack(|| classify(sql))
    }

    pub fn execute_request_statement(
        &self,
        sql: &str,
        params: &Parameters,
        budget: &mut RequestBudget,
        token: &crate::CancellationToken,
    ) -> Result<QueryResult> {
        let kind = self.with_cancellation(token, || self.known_statement_kind(sql))?;
        self.execute_classified(kind, sql, params, budget, token)
    }

    fn execute_classified(
        &self,
        kind: RequestStatementKind,
        sql: &str,
        params: &Parameters,
        budget: &mut RequestBudget,
        token: &crate::CancellationToken,
    ) -> Result<QueryResult> {
        self.with_cancellation(token, || {
            let results = budget.results;
            let reads = remaining(budget.max_reads, budget.rows_read);
            let mutations = remaining(budget.max_mutations, budget.row_mutations);
            let steps = remaining(budget.max_steps, budget.vm_steps);
            let catalog_reads = remaining(budget.max_catalog_reads, budget.catalog_rows_read);
            match kind {
                RequestStatementKind::Read => {
                    let measured = self.select_metered(
                        sql,
                        params,
                        results,
                        crate::ReadWorkLimits {
                            max_rows_read: reads,
                            max_vm_steps: steps,
                        },
                    );
                    budget.rows_read += measured.work.rows_read;
                    budget.vm_steps += measured.work.vm_steps;
                    request_outcome(
                        measured.outcome,
                        measured.work.read_budget_exhausted || measured.work.vm_budget_exhausted,
                        token,
                    )
                }
                RequestStatementKind::Info => {
                    let measured = self.info_metered(
                        sql,
                        params,
                        results,
                        crate::InfoWorkLimits {
                            max_catalog_rows_read: catalog_reads,
                            max_vm_steps: steps,
                        },
                    );
                    budget.catalog_rows_read += measured.work.catalog_rows_read;
                    budget.vm_steps += measured.work.vm_steps;
                    request_outcome(
                        measured.outcome,
                        measured.work.catalog_budget_exhausted || measured.work.vm_budget_exhausted,
                        token,
                    )
                }
                RequestStatementKind::Write => {
                    let measured = self.write_metered(
                        sql,
                        params,
                        results,
                        crate::WriteWorkLimits {
                            max_rows_read: reads,
                            max_row_mutations: mutations,
                            max_vm_steps: steps,
                            max_log_bytes: None,
                        },
                    );
                    budget.rows_read += measured.work.rows_read;
                    budget.row_mutations += measured.work.row_mutations;
                    budget.vm_steps += measured.work.vm_steps;
                    request_outcome(
                        measured.outcome,
                        measured.work.read_budget_exhausted
                            || measured.work.mutation_budget_exhausted
                            || measured.work.vm_budget_exhausted
                            || measured.work.log_bytes_budget_exhausted,
                        token,
                    )
                }
                RequestStatementKind::Explain | RequestStatementKind::Schema => {
                    let limits = crate::CreateWorkLimits {
                        max_rows_read: reads,
                        max_schema_rows_read: catalog_reads,
                        max_row_mutations: mutations,
                        max_vm_steps: steps,
                        max_log_bytes: None,
                    };
                    let measured = if kind == RequestStatementKind::Explain {
                        self.explain_metered(sql, params, results, limits)
                    } else {
                        self.create_metered(sql, params, results, limits)
                            .or_else(|| self.schema_metered(sql, params, results, limits))
                            .or_else(|| self.ddl_metered(sql, params, results, limits))
                    }
                    .ok_or_else(|| {
                        Error::Unsupported("statement has no checked service execution path".into())
                    })?;
                    budget.rows_read += measured.work.rows_read;
                    budget.catalog_rows_read += measured.work.schema_rows_read;
                    budget.row_mutations += measured.work.row_mutations;
                    budget.vm_steps += measured.work.vm_steps;
                    request_outcome(
                        measured.outcome,
                        measured.work.read_budget_exhausted
                            || measured.work.schema_budget_exhausted
                            || measured.work.mutation_budget_exhausted
                            || measured.work.vm_budget_exhausted
                            || measured.work.log_bytes_budget_exhausted,
                        token,
                    )
                }
            }
        })
    }
}

fn remaining(limit: Option<u64>, used: u64) -> Option<u64> {
    limit.map(|limit| limit.saturating_sub(used))
}

fn request_outcome(
    outcome: Result<QueryResult>,
    exhausted: bool,
    token: &crate::CancellationToken,
) -> Result<QueryResult> {
    match outcome {
        Err(Error::Engine(turso_core::LimboError::Interrupt))
            if exhausted && !token.is_cancelled() =>
        {
            Err(Error::Limit("request work limit exceeded".into()))
        }
        result => result,
    }
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AtomicRequest {
    statements: Vec<crate::RequestStatement>,
    read_only: bool,
    #[serde(default)]
    work_limits: Option<crate::RequestWorkLimits>,
}

fn hosted_budget(limits: &crate::RequestWorkLimits) -> Result<RequestBudget> {
    RequestBudget::new(
        limits.rows_read.unwrap_or(1_000_000),
        limits.row_mutations.unwrap_or(100_000),
        limits.vm_steps.unwrap_or(10_000_000),
    )
}

pub(crate) fn owner_budget(limits: &crate::RequestWorkLimits) -> Result<RequestBudget> {
    Ok(RequestBudget::for_owner(limits))
}

/// Whether every statement of a request reads or writes rows. A body that cannot be
/// read counts as one: it fails on its own without touching the database.
fn only_changes_rows(body: &str) -> bool {
    let Ok(request) = crate::decode_wire_json::<AtomicRequest>(body) else {
        return true;
    };
    request.statements.iter().all(|statement| {
        !matches!(
            classify(&statement.sql),
            Ok(RequestStatementKind::Schema
                | RequestStatementKind::Info
                | RequestStatementKind::Explain)
        )
    })
}

fn classify(sql: &str) -> Result<RequestStatementKind> {
    if sql.len() > 65_536 || romeql_parser::split_script(sql)?.len() != 1 {
        return Err(Error::Validation(
            "request SQL requires exactly one bounded statement".into(),
        ));
    }
    crate::guard::internal_names(sql)?;
    let tokens = romeql_parser::tokenize(sql)?;
    for pair in tokens.windows(2) {
        if pair[1].text == "("
            && matches!(
                pair[0].kind,
                romeql_parser::Kind::Word
                    | romeql_parser::Kind::Identifier
                    | romeql_parser::Kind::String
            )
        {
            let name = pair[0].text.to_ascii_lowercase();
            if name.starts_with("pragma_")
                || matches!(
                    name.as_str(),
                    "load_extension"
                        | "readfile"
                        | "writefile"
                        | "csv"
                        | "sqlite_dbpage"
                        | "sqlite_dbdata"
                        | "sqlite_dbptr"
                )
            {
                return Err(Error::Unsupported(
                    "host and maintenance functions are not available through the service".into(),
                ));
            }
        }
    }
    let sql = crate::timeout::split(sql)?.map_or(sql, |(statement, _)| statement);
    use romeql_parser::Statement;
    use RequestStatementKind::*;
    Ok(match romeql_parser::parse(sql)? {
        Statement::SelectRecord(_) | Statement::SelectRecordProjection { .. } => Read,
        Statement::Info { .. } => Info,
        Statement::Insert { .. }
        | Statement::Upsert { .. }
        | Statement::Patch { .. }
        | Statement::PatchWhere { .. }
        | Statement::Delete { .. }
        | Statement::Relate { .. }
        | Statement::MutateDocument { .. } => Write,
        Statement::Sql(native) => {
            use turso_parser::ast::{Cmd, Stmt};
            let normalized = crate::update::normalize(&native)?;
            let native = normalized
                .as_ref()
                .map_or(native.as_str(), |value| value.sql.as_str());
            let syntax = namespace_syntax(native)?;
            let expanded =
                crate::select::expand_paths(&crate::select::expand_records(None, &syntax)?)?;
            match crate::select::parsed(&expanded)? {
                Cmd::Explain(_) | Cmd::ExplainQueryPlan { .. } => Explain,
                Cmd::Stmt(Stmt::Select(_)) => Read,
                Cmd::Stmt(Stmt::Insert { .. } | Stmt::Update(_) | Stmt::Delete { .. }) => Write,
                Cmd::Stmt(
                    Stmt::CreateTable {
                        temporary: false, ..
                    }
                    | Stmt::CreateIndex { using: None, .. }
                    | Stmt::CreateView {
                        temporary: false, ..
                    }
                    | Stmt::DropTable { .. }
                    | Stmt::DropView { .. }
                    | Stmt::DropIndex { .. }
                    | Stmt::AlterTable(_)
                    | Stmt::Reindex { name: Some(_), .. },
                ) => Schema,
                _ => {
                    return Err(Error::Unsupported(
                        "statement is not available through the service".into(),
                    ))
                }
            }
        }
        _ => Schema,
    })
}

fn namespace_syntax(sql: &str) -> Result<String> {
    let tokens = romeql_parser::tokenize(sql)?;
    let mut syntax = sql.to_owned();
    for tokens in tokens.windows(5).rev() {
        if tokens[0].kind == romeql_parser::Kind::Word
            && tokens[1].text == ":"
            && tokens[2].text == ":"
            && tokens[3].kind == romeql_parser::Kind::Word
            && tokens[4].text == "("
            && tokens[0].end == tokens[1].start
            && tokens[1].end == tokens[2].start
            && tokens[2].end == tokens[3].start
        {
            syntax.replace_range(
                tokens[0].start..tokens[3].end,
                "romedb_classification_function",
            );
        }
    }
    Ok(syntax)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_classification_preserves_field_updates_and_namespaced_functions() {
        for sql in [
            "UPDATE docs:p1 SET title=$title",
            "UPDATE docs:p1 UNSET optional",
            "UPDATE docs SET profile.city=$city WHERE id=$id",
        ] {
            assert_eq!(
                Connection::request_statement_kind(sql).unwrap(),
                RequestStatementKind::Write,
                "{sql}"
            );
        }
        for sql in [
            "SELECT app::normalize($value)",
            "SELECT search::analyze('text',$value)",
            "SELECT id FROM docs WHERE id=type::record('docs',$key)",
        ] {
            assert_eq!(
                Connection::request_statement_kind(sql).unwrap(),
                RequestStatementKind::Read,
                "{sql}"
            );
        }
        for sql in [
            "SELECT readfile('secret')",
            "SELECT 'load_extension'('secret')",
            "SELECT * FROM pragma_table_info('docs')",
            "SELECT 1; DELETE FROM docs",
        ] {
            assert!(Connection::request_statement_kind(sql).is_err(), "{sql}");
        }
    }

    const PAST_THE_CEILING: &str = "WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM n WHERE x<1000001) SELECT count(*) FROM n";

    fn atomic_body(work_limits: serde_json::Value) -> String {
        serde_json::json!({"readOnly":true,"statements":[{"sql":PAST_THE_CEILING}],"workLimits":work_limits})
            .to_string()
    }

    #[test]
    fn hosted_ceilings_are_the_default_and_no_request_raises_them() {
        let refused = |reads, mutations, steps| {
            RequestBudget::new(reads, mutations, steps)
                .unwrap_err()
                .code()
                == "RDB_VALIDATION"
        };
        assert!(refused(1_000_001, 100_000, 10_000_000));
        assert!(refused(1_000_000, 100_001, 10_000_000));
        assert!(refused(1_000_000, 100_000, 10_000_001));
        let envelope = |limits: &str| {
            format!(
                r#"{{"requestId":"r","afterSequence":0,"statements":[{{"sql":"SELECT 1"}}],"workLimits":{limits}}}"#
            )
        };
        let budget = crate::RequestEnvelope::parse(&envelope("{}"), false)
            .unwrap()
            .budget()
            .unwrap();
        assert_eq!(budget.max_reads, Some(1_000_000));
        assert_eq!(budget.max_mutations, Some(100_000));
        assert_eq!(budget.max_steps, Some(10_000_000));
        assert_eq!(budget.max_catalog_reads, Some(1_000_000));
        for limits in [
            r#"{"rowsRead":1000001}"#,
            r#"{"rowMutations":100001}"#,
            r#"{"vmSteps":10000001}"#,
        ] {
            assert_eq!(
                crate::RequestEnvelope::parse(&envelope(limits), false)
                    .err()
                    .unwrap()
                    .code,
                "RDB_VALIDATION"
            );
        }
        let database = crate::Database::open(":memory:").unwrap();
        let connection = database.connect().unwrap();
        let token = crate::CancellationToken::new();
        assert_eq!(
            connection
                .execute_atomic_request(&atomic_body(serde_json::json!({})), &token)
                .unwrap_err()
                .code(),
            "RDB_LIMIT"
        );
    }

    #[test]
    fn an_owner_request_has_only_its_own_limits_and_still_stops_at_a_deadline() {
        let database = crate::Database::open(":memory:").unwrap();
        let connection = database.connect().unwrap();
        let token = crate::CancellationToken::new();
        let run = |limits, token: &crate::CancellationToken| {
            connection.execute_atomic_owner_request(&atomic_body(limits), token)
        };
        let reply: serde_json::Value =
            serde_json::from_str(&run(serde_json::json!({}), &token).unwrap()).unwrap();
        assert!(reply["executionWork"]["vmSteps"].as_u64().unwrap() > 10_000_000);
        assert_eq!(
            run(serde_json::json!({"vmSteps":1000}), &token)
                .unwrap_err()
                .code(),
            "RDB_LIMIT"
        );
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(20);
        assert_eq!(
            run(
                serde_json::json!({}),
                &crate::CancellationToken::with_deadline(deadline)
            )
            .unwrap_err()
            .code(),
            "RDB_CANCELLED"
        );
    }

    #[test]
    fn checked_direct_field_updates_keep_parameters_and_removal_semantics() {
        let database = crate::Database::open(":memory:").unwrap();
        let connection = database.connect().unwrap();
        connection
            .execute("CREATE TABLE docs;", &Parameters::new())
            .unwrap();
        connection
            .execute(
                "INSERT INTO docs {id:docs:p1,title:'original',optional:null}",
                &Parameters::new(),
            )
            .unwrap();
        let token = crate::CancellationToken::new();
        let mut budget = RequestBudget::new(100, 10, 100000).unwrap();
        let params = Parameters::from([("$title".into(), crate::Value::String("updated".into()))]);
        connection
            .execute_request_statement(
                "UPDATE docs:p1 SET title=$title",
                &params,
                &mut budget,
                &token,
            )
            .unwrap();
        connection
            .execute_request_statement(
                "UPDATE docs:p1 UNSET optional",
                &Parameters::new(),
                &mut budget,
                &token,
            )
            .unwrap();
        assert_eq!(budget.row_mutations, 2);
        let record = crate::Record {
            table: "docs".into(),
            key: crate::Key::String("p1".into()),
        };
        let document = connection.get(&record).unwrap().unwrap();
        assert_eq!(document["title"], crate::Value::String("updated".into()));
        assert!(!document.contains_key("optional"));
    }
}
