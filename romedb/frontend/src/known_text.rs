//! What is already known about statement texts that a connection repeats.
//!
//! Loading data sends one text many times with other parameters. The service
//! and the write path each take the text apart several times to classify it, to
//! expand RomeQL syntax and to keep managed names out of native SQL. For a plain
//! SQL write that is more work than the write itself.
//!
//! Only facts that follow from the text alone are remembered between requests.
//! What depends on the schema is checked again, or kept inside one atomic scope.
use crate::{Connection, Parameters, QueryResult, RequestStatementKind, Result, ResultLimits};
use romeql_parser::Kind;
use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex, MutexGuard};
use turso_parser::ast::{Cmd, InsertBody, OneSelect, Stmt};

/// Reaching either bound starts over.
const MOST_TEXTS: usize = 64;
const MOST_BYTES: usize = 512 * 1024;

#[derive(Default)]
pub(crate) struct KnownTexts(Mutex<Texts>);

#[derive(Default)]
struct Texts {
    bytes: usize,
    facts: HashMap<String, Facts>,
}

#[derive(Clone, Default)]
struct Facts {
    kind: Option<RequestStatementKind>,
    /// Set for a native write that ran through every check: all names in it, in
    /// lower case. It stays native while none of them is a collection.
    native_names: Option<Arc<BTreeSet<String>>>,
}

impl KnownTexts {
    fn lock(&self) -> MutexGuard<'_, Texts> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn get(&self, sql: &str) -> Option<Facts> {
        self.lock().facts.get(sql).cloned()
    }

    fn update(&self, sql: &str, change: impl FnOnce(&mut Facts)) {
        if sql.len() > MOST_BYTES {
            return;
        }
        let mut texts = self.lock();
        if !texts.facts.contains_key(sql) {
            if texts.facts.len() >= MOST_TEXTS || texts.bytes + sql.len() > MOST_BYTES {
                *texts = Texts::default();
            }
            texts.bytes += sql.len();
        }
        change(texts.facts.entry(sql.to_owned()).or_default());
    }
}

/// `INSERT ... VALUES`, `UPDATE` or `DELETE` without a leading `WITH`.
pub(crate) fn is_plain_write(command: &Cmd) -> bool {
    match command {
        Cmd::Stmt(Stmt::Insert {
            with: None,
            body: InsertBody::Select(select, _),
            ..
        }) => select.with.is_none() && matches!(select.body.select, OneSelect::Values(_)),
        Cmd::Stmt(Stmt::Update(update)) => update.with.is_none() && update.from.is_none(),
        Cmd::Stmt(Stmt::Delete { with: None, .. }) => true,
        _ => false,
    }
}

impl Connection {
    pub(crate) fn known_statement_kind(&self, sql: &str) -> Result<RequestStatementKind> {
        if let Some(kind) = self.known_texts.get(sql).and_then(|facts| facts.kind) {
            return Ok(kind);
        }
        let kind = Self::request_statement_kind(sql)?;
        self.known_texts
            .update(sql, |facts| facts.kind = Some(kind));
        Ok(kind)
    }

    /// Call after `sql` ran as a native write. `sql` must need no expansion.
    pub(crate) fn remember_native_write(&self, sql: &str) -> Result<()> {
        let names = crate::guard::native_tokens(sql)?
            .into_iter()
            .filter(|token| matches!(token.kind, Kind::Word | Kind::Identifier | Kind::String))
            .map(|token| token.text.to_ascii_lowercase())
            .collect();
        self.known_texts
            .update(sql, |facts| facts.native_names = Some(Arc::new(names)));
        Ok(())
    }

    /// Run a write that is known to be native, in its own savepoint as the
    /// complete path does. `None` means that the complete path must decide.
    pub(crate) fn known_native_write(
        &self,
        sql: &str,
        params: &Parameters,
        limits: ResultLimits,
    ) -> Result<Option<QueryResult>> {
        let Some(names) = self
            .known_texts
            .get(sql)
            .and_then(|facts| facts.native_names)
        else {
            return Ok(None);
        };
        self.atomic(|| {
            let collections = self.collection_names()?;
            if names.iter().any(|name| collections.contains(name)) {
                return Ok(None);
            }
            self.take_graph_counters();
            self.take_graph_plan();
            let mut statement = match self.kept_statements.take(sql) {
                Some(statement) => {
                    self.interrupt_if_cancelled()?;
                    statement
                }
                None => self.prepare(sql)?,
            };
            let result = self
                .run_native(&mut statement, params, Some(limits))?
                .result;
            self.kept_statements.keep(sql, statement);
            Ok(Some(result))
        })
    }
}
