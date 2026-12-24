//! Compiled internal statements, kept while an atomic scope is open.
//!
//! A request repeats a few internal statements many times: a commit with 250
//! edges reads the same catalog rows and checks the same endpoint tables 500
//! times. Compiling each one again costs more than running it. The decoded
//! collection definitions are kept for the same time, under the same rules.
use crate::{Collection, Connection, EngineValue, Result};
use std::collections::{HashMap, HashSet};
use std::num::NonZeroUsize;
use std::sync::{Arc, Mutex};
use turso_core::Statement;

/// More distinct texts than one request normally uses. Reaching it starts over.
const MOST_STATEMENTS: usize = 64;
const MOST_COLLECTIONS: usize = 64;
const MOST_ENDPOINTS: usize = 4096;

/// Statements are kept only until the outermost scope ends. A rollback can undo
/// a schema change and return the schema version to an earlier number, so the
/// engine could not tell that a statement compiled in between is out of date.
#[derive(Default)]
pub(crate) struct KeptStatements(Mutex<Kept>);

#[derive(Default)]
struct Kept {
    open_scopes: usize,
    statements: HashMap<String, Statement>,
    collections: HashMap<String, Arc<Collection>>,
    collection_names: Option<Arc<HashSet<String>>>,
    /// Encoded node ids that this transaction already checked and wrote again
    /// for an edge. No statement has deleted a row since.
    endpoints: HashSet<Vec<u8>>,
}

impl Connection {
    /// Run `work` on the compiled form of an internal statement.
    pub(crate) fn with_kept_statement<T>(
        &self,
        sql: &str,
        params: &[EngineValue],
        work: impl FnOnce(&mut Statement) -> Result<T>,
    ) -> Result<T> {
        if changes_catalog(sql) {
            self.kept_statements.clear();
        } else if starts_with_any(sql, &["DELETE"]) {
            self.kept_statements.forget_endpoints();
        }
        let mut statement = match self.kept_statements.take(sql) {
            Some(statement) => {
                self.interrupt_if_cancelled()?;
                statement
            }
            None => self.prepare(sql)?,
        };
        for (i, value) in params.iter().enumerate() {
            statement.bind_at(
                NonZeroUsize::new(i + 1).expect("one-based parameter"),
                value.clone(),
            )?;
        }
        let output = work(&mut statement)?;
        self.kept_statements.keep(sql, statement);
        Ok(output)
    }
}

impl KeptStatements {
    pub(crate) fn enter(&self) -> Scope<'_> {
        self.lock().open_scopes += 1;
        Scope(self)
    }

    pub(crate) fn clear(&self) {
        let dropped = self.lock().empty();
        drop(dropped);
    }

    /// The statement leaves the map while it runs, so a nested use of the same
    /// text compiles its own copy.
    pub(crate) fn take(&self, sql: &str) -> Option<Statement> {
        self.lock().statements.remove(sql)
    }

    /// Keep a statement that ran to its end. One that failed is dropped instead.
    pub(crate) fn keep(&self, sql: &str, mut statement: Statement) {
        if self.lock().open_scopes == 0 || !is_row_statement(sql) || statement.reset().is_err() {
            return;
        }
        statement.clear_bindings();
        statement.reset_metrics();
        let mut kept = self.lock();
        let full = if kept.statements.len() >= MOST_STATEMENTS {
            std::mem::take(&mut kept.statements)
        } else {
            HashMap::new()
        };
        kept.statements.insert(sql.to_owned(), statement);
        drop(kept);
        drop(full);
    }

    pub(crate) fn collection(&self, name: &str) -> Option<Arc<Collection>> {
        self.lock().collections.get(name).cloned()
    }

    pub(crate) fn keep_collection(&self, name: &str, collection: &Arc<Collection>) {
        let mut kept = self.lock();
        if kept.open_scopes == 0 {
            return;
        }
        if kept.collections.len() >= MOST_COLLECTIONS {
            kept.collections.clear();
        }
        kept.collections.insert(name.to_owned(), collection.clone());
    }

    pub(crate) fn collection_names(&self) -> Option<Arc<HashSet<String>>> {
        self.lock().collection_names.clone()
    }

    pub(crate) fn keep_collection_names(&self, names: &Arc<HashSet<String>>) {
        let mut kept = self.lock();
        if kept.open_scopes > 0 {
            kept.collection_names = Some(names.clone());
        }
    }

    pub(crate) fn has_endpoint(&self, id: &[u8]) -> bool {
        self.lock().endpoints.contains(id)
    }

    pub(crate) fn keep_endpoint(&self, id: Vec<u8>) {
        let mut kept = self.lock();
        if kept.open_scopes == 0 {
            return;
        }
        if kept.endpoints.len() >= MOST_ENDPOINTS {
            kept.endpoints.clear();
        }
        kept.endpoints.insert(id);
    }

    fn forget_endpoints(&self) {
        self.lock().endpoints.clear();
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Kept> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl Kept {
    /// What was kept, for the caller to drop after it releases the lock.
    fn empty(&mut self) -> Kept {
        std::mem::replace(
            self,
            Kept {
                open_scopes: self.open_scopes,
                ..Kept::default()
            },
        )
    }
}

pub(crate) struct Scope<'a>(&'a KeptStatements);

impl Drop for Scope<'_> {
    fn drop(&mut self) {
        let mut kept = self.0.lock();
        kept.open_scopes -= 1;
        if kept.open_scopes == 0 {
            let dropped = kept.empty();
            drop(kept);
            drop(dropped);
        }
    }
}

/// False for text that can change or undo the schema. Kept statements are
/// dropped before it runs.
pub(crate) fn keeps_compiled_statements(sql: &str) -> bool {
    is_row_statement(sql) || starts_with_any(sql, &["WITH", "SAVEPOINT", "RELEASE"])
}

fn changes_catalog(sql: &str) -> bool {
    !starts_with_any(sql, &["SELECT"]) && sql.contains("__romedb_catalog")
}

fn is_row_statement(sql: &str) -> bool {
    starts_with_any(sql, &["SELECT", "INSERT", "UPDATE", "DELETE"])
}

fn starts_with_any(sql: &str, words: &[&str]) -> bool {
    words.iter().any(|word| {
        sql.get(..word.len())
            .is_some_and(|start| start.eq_ignore_ascii_case(word))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{collect_rows, Database, Error, Parameters};

    fn kept(c: &Connection) -> usize {
        c.kept_statements.lock().statements.len()
    }

    #[test]
    fn statements_are_reused_inside_a_scope_and_dropped_after_it() {
        let db = Database::open(":memory:").unwrap();
        let c = db.connect().unwrap();
        c.execute("CREATE TABLE docs", &Parameters::new()).unwrap();
        c.atomic(|| {
            c.catalog("docs")?;
            let after_one = kept(&c);
            assert!(after_one > 0);
            c.catalog("docs")?;
            assert_eq!(kept(&c), after_one);
            assert!(matches!(c.catalog("missing"), Err(Error::NotFound(_))));
            c.catalog("docs")?;
            Ok(())
        })
        .unwrap();
        assert_eq!(kept(&c), 0);
        c.catalog("docs").unwrap();
        assert_eq!(kept(&c), 0);
    }

    #[test]
    fn a_rolled_back_schema_change_drops_statements_compiled_after_it() {
        let db = Database::open(":memory:").unwrap();
        let c = db.connect().unwrap();
        let read = || c.run("SELECT * FROM native", &[]);
        c.atomic(|| {
            let undone: Result<()> = c.atomic(|| {
                c.run("CREATE TABLE native(a, b)", &[])?;
                c.run("INSERT INTO native VALUES (1, 2)", &[])?;
                assert_eq!(read()?[0].len(), 2);
                Err(Error::Validation("undo".into()))
            });
            assert!(undone.is_err());
            assert_eq!(kept(&c), 0);
            c.run("CREATE TABLE other(z)", &[])?;
            c.run("INSERT INTO other VALUES (7)", &[])?;
            c.run("CREATE TABLE native(a)", &[])?;
            c.run("INSERT INTO native VALUES (3)", &[])?;
            assert_eq!(read()?, vec![vec![EngineValue::from_i64(3)]]);
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn a_nested_use_of_the_same_text_runs_its_own_copy() {
        let db = Database::open(":memory:").unwrap();
        let c = db.connect().unwrap();
        let sql = "SELECT ?1";
        c.atomic(|| {
            let one = [EngineValue::from_i64(1)];
            let two = [EngineValue::from_i64(2)];
            c.run(sql, &one)?;
            c.with_kept_statement(sql, &one, |outer| {
                assert_eq!(c.run(sql, &two)?, vec![two.to_vec()]);
                assert_eq!(collect_rows(outer)?, vec![one.to_vec()]);
                Ok(())
            })
        })
        .unwrap();
    }
}
