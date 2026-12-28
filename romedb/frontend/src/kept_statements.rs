//! Compiled statements that a connection keeps for the next use of the same text.
//!
//! A request repeats a few internal statements many times: a commit with 250
//! edges reads the same catalog rows and checks the same endpoint tables 500
//! times. Small requests repeat them from one request to the next. Compiling a
//! statement again costs more than running it.
//!
//! The decoded collection definitions are kept only while an atomic scope is
//! open, because another connection can change them between two requests.
use crate::{Collection, Connection, EngineValue, Result};
use std::collections::{HashMap, HashSet};
use std::num::NonZeroUsize;
use std::sync::{Arc, Mutex};
use turso_core::{schema::Schema, Statement};

/// More distinct texts than one request normally uses. Reaching it drops the
/// texts that were not used since the last time.
const MOST_STATEMENTS: usize = 64;
/// Longer texts are kept only while an atomic scope is open.
const LONGEST_BETWEEN_SCOPES: usize = 4096;
const MOST_COLLECTIONS: usize = 64;
const MOST_ENDPOINTS: usize = 4096;

/// A kept statement is used only while the connection has the same schema object
/// that it had when the statement was compiled. The engine also checks the schema
/// version when the statement starts.
///
/// After this connection changed the schema, statements are kept only until the
/// outermost scope ends, for as long as the transaction is open. A rollback can
/// undo the change and return the schema version to an earlier number.
#[derive(Default)]
pub(crate) struct KeptStatements(Mutex<Kept>);

#[derive(Default)]
struct Kept {
    open_scopes: usize,
    schema_changed: bool,
    schema: Option<Arc<Schema>>,
    statements: HashMap<String, Statement>,
    older_statements: HashMap<String, Statement>,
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
        let mut statement = self.kept_or_prepared(sql)?;
        for (i, value) in params.iter().enumerate() {
            statement.bind_at(
                NonZeroUsize::new(i + 1).expect("one-based parameter"),
                value.clone(),
            )?;
        }
        let output = work(&mut statement)?;
        self.keep_statement(sql, statement);
        Ok(output)
    }

    /// The statement leaves the store while it runs, so a nested use of the same
    /// text compiles its own copy. Give it back with [`Self::keep_statement`].
    pub(crate) fn kept_or_prepared(&self, sql: &str) -> Result<Statement> {
        self.engine.maybe_update_schema();
        let auto_commit = self.engine.get_auto_commit();
        let schema = self.engine.current_schema();
        if let Some(statement) = self.kept_statements.take(sql, &schema, auto_commit) {
            self.interrupt_if_cancelled()?;
            return Ok(statement);
        }
        Ok(self.prepare(sql)?)
    }

    /// Keep a statement that ran to its end. Drop one that failed instead.
    pub(crate) fn keep_statement(&self, sql: &str, statement: Statement) {
        self.kept_statements
            .keep(sql, statement, self.engine.current_schema());
    }

    /// Call before `sql` is compiled.
    pub(crate) fn forget_statements_changed_by(&self, sql: &str) {
        if is_row_statement(sql) || starts_with_any(sql, &["WITH", "SAVEPOINT", "RELEASE"]) {
            return;
        }
        let auto_commit = self.engine.get_auto_commit();
        let only_transaction = starts_with_any(sql, &["BEGIN", "COMMIT", "END"])
            || sql.trim_end().eq_ignore_ascii_case("ROLLBACK");
        if only_transaction {
            self.kept_statements.transaction_boundary(auto_commit);
        } else {
            self.kept_statements.schema_changes();
        }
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

    fn schema_changes(&self) {
        let mut kept = self.lock();
        let dropped = kept.empty();
        kept.schema_changed = true;
        drop(kept);
        drop(dropped);
    }

    fn transaction_boundary(&self, auto_commit: bool) {
        let mut kept = self.lock();
        let dropped = if kept.schema_changed {
            kept.empty()
        } else {
            kept.empty_except_statements()
        };
        kept.schema_changed &= !auto_commit;
        drop(kept);
        drop(dropped);
    }

    fn take(&self, sql: &str, schema: &Arc<Schema>, auto_commit: bool) -> Option<Statement> {
        let mut kept = self.lock();
        let other_schema = kept
            .schema
            .as_ref()
            .is_some_and(|compiled| !Arc::ptr_eq(compiled, schema));
        if other_schema || (kept.schema_changed && auto_commit) {
            let dropped = kept.empty_statements();
            kept.schema_changed &= !auto_commit;
            drop(kept);
            drop(dropped);
            return None;
        }
        let statement = kept.statements.remove(sql);
        statement.or_else(|| kept.older_statements.remove(sql))
    }

    fn keep(&self, sql: &str, mut statement: Statement, schema: Arc<Schema>) {
        {
            let kept = self.lock();
            let between_scopes = !kept.schema_changed && sql.len() <= LONGEST_BETWEEN_SCOPES;
            if kept.open_scopes == 0 && !between_scopes {
                return;
            }
        }
        if !is_row_statement(sql) || statement.reset().is_err() {
            return;
        }
        statement.clear_bindings();
        statement.reset_metrics();
        let mut kept = self.lock();
        let mut dropped = Kept::default();
        match &kept.schema {
            Some(compiled) if Arc::ptr_eq(compiled, &schema) => {}
            _ => {
                dropped = kept.empty_statements();
                kept.schema = Some(schema);
            }
        }
        if kept.statements.len() >= MOST_STATEMENTS {
            let newer = std::mem::take(&mut kept.statements);
            dropped.older_statements = std::mem::replace(&mut kept.older_statements, newer);
        }
        kept.statements.insert(sql.to_owned(), statement);
        drop(kept);
        drop(dropped);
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
                schema_changed: self.schema_changed,
                ..Kept::default()
            },
        )
    }

    fn empty_statements(&mut self) -> Kept {
        Kept {
            schema: self.schema.take(),
            statements: std::mem::take(&mut self.statements),
            older_statements: std::mem::take(&mut self.older_statements),
            ..Kept::default()
        }
    }

    fn empty_except_statements(&mut self) -> Kept {
        let statements = self.empty_statements();
        let dropped = self.empty();
        self.schema = statements.schema;
        self.statements = statements.statements;
        self.older_statements = statements.older_statements;
        dropped
    }

    /// Statements with a long text, which stay only while a scope is open.
    fn take_long_statements(&mut self) -> Vec<Statement> {
        let is_long = |sql: &String| sql.len() > LONGEST_BETWEEN_SCOPES;
        let mut long: Vec<_> = self
            .statements
            .extract_if(|sql, _| is_long(sql))
            .map(|(_, statement)| statement)
            .collect();
        long.extend(
            self.older_statements
                .extract_if(|sql, _| is_long(sql))
                .map(|(_, statement)| statement),
        );
        long
    }
}

pub(crate) struct Scope<'a>(&'a KeptStatements);

impl Drop for Scope<'_> {
    fn drop(&mut self) {
        let mut kept = self.0.lock();
        kept.open_scopes -= 1;
        if kept.open_scopes == 0 {
            let dropped = if kept.schema_changed {
                kept.empty()
            } else {
                kept.empty_except_statements()
            };
            let long = kept.take_long_statements();
            drop(kept);
            drop(dropped);
            drop(long);
        }
    }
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
        let kept = c.kept_statements.lock();
        kept.statements.len() + kept.older_statements.len()
    }

    fn plain(c: &Connection, sql: &str) -> Result<crate::QueryResult> {
        c.execute(sql, &Parameters::new())
    }

    /// The outcome of `sql`, from a kept statement when there is one, and the
    /// outcome of a text that no statement was compiled for.
    fn both(c: &Connection, sql: &str, unique: usize) -> (String, String) {
        let outcome = |sql: &str| match plain(c, sql) {
            Ok(result) => format!("{:?} {:?}", result.columns, result.rows),
            Err(error) => format!("{} {error}", error.code()),
        };
        (outcome(sql), outcome(&format!("{sql} /* {unique} */")))
    }

    struct Dir(std::path::PathBuf);
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn mvcc_file() -> (Dir, Database) {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let name = format!("romedb-kept-{}-{n}", std::process::id());
        let dir = Dir(std::env::temp_dir().join(name));
        std::fs::create_dir(&dir.0).unwrap();
        let path = dir.0.join("kept.romedb");
        std::fs::File::create(&path).unwrap();
        let db = Database::create_mvcc(path.to_str().unwrap()).unwrap();
        (dir, db)
    }

    #[test]
    fn definitions_are_dropped_after_a_scope_and_statements_are_reused() {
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
        let after_scope = kept(&c);
        assert!(after_scope > 0);
        assert!(c.kept_statements.collection("docs").is_none());
        c.catalog("docs").unwrap();
        assert_eq!(kept(&c), after_scope);
        plain(&c, "CREATE TABLE more").unwrap();
        assert!(c.kept_statements.lock().schema_changed);
        c.catalog("more").unwrap();
        assert!(!c.kept_statements.lock().schema_changed);
    }

    #[test]
    fn a_call_reuses_the_statements_of_the_call_before_it() {
        let (_dir, db) = mvcc_file();
        let c = db.connect().unwrap();
        plain(&c, "CREATE TABLE native(a INTEGER PRIMARY KEY, b)").unwrap();
        plain(&c, "INSERT INTO native VALUES (1, 'one'), (2, 'two')").unwrap();
        let sql = "SELECT b FROM native WHERE a = $a";
        let read = |a| {
            let params = Parameters::from([("$a".to_string(), crate::Value::Integer(a))]);
            c.execute(sql, &params).unwrap().rows
        };
        assert_eq!(read(1), vec![vec![crate::Value::String("one".into())]]);
        assert!(c.kept_statements.lock().statements.contains_key(sql));
        let before = kept(&c);
        for boundary in ["BEGIN CONCURRENT", "COMMIT", "BEGIN", "ROLLBACK"] {
            assert_eq!(read(2), vec![vec![crate::Value::String("two".into())]]);
            plain(&c, boundary).unwrap();
            assert!(c.kept_statements.lock().statements.contains_key(sql));
        }
        assert!(read(3).is_empty());
        assert_eq!(kept(&c), before);
        let unbound = plain(&c, sql).unwrap();
        assert!(
            unbound.rows.is_empty(),
            "values of an earlier call are gone"
        );
    }

    #[test]
    fn many_texts_and_long_texts_do_not_stay() {
        let db = Database::open(":memory:").unwrap();
        let c = db.connect().unwrap();
        plain(&c, "CREATE TABLE native(a)").unwrap();
        for n in 0..10 * MOST_STATEMENTS {
            plain(&c, &format!("SELECT a FROM native WHERE a = {n}")).unwrap();
            assert!(kept(&c) <= 2 * MOST_STATEMENTS);
        }
        let long = format!(
            "SELECT a FROM native WHERE a = '{}'",
            "x".repeat(LONGEST_BETWEEN_SCOPES)
        );
        c.atomic(|| plain(&c, &long)).unwrap();
        plain(&c, &long).unwrap();
        let store = c.kept_statements.lock();
        assert!(!store.statements.contains_key(&long));
        assert!(!store.older_statements.contains_key(&long));
    }

    #[test]
    fn a_schema_change_of_another_connection_is_seen() {
        let (_dir, db) = mvcc_file();
        let (c, other) = (db.connect().unwrap(), db.connect().unwrap());
        plain(&c, "CREATE TABLE native(a)").unwrap();
        plain(&c, "INSERT INTO native VALUES (1)").unwrap();
        let read = || plain(&c, "SELECT * FROM native").unwrap();
        assert_eq!(read().columns, ["a"]);
        plain(&other, "ALTER TABLE native ADD COLUMN b DEFAULT 5").unwrap();
        assert_eq!(read().columns, ["a", "b"]);
        assert_eq!(read().rows[0].len(), 2);
        plain(&other, "DROP TABLE native").unwrap();
        assert!(plain(&c, "SELECT * FROM native").is_err());
        plain(&other, "CREATE TABLE native").unwrap();
        plain(&other, "INSERT INTO native {id: native:1, z: 9}").unwrap();
        assert!(matches!(
            read().rows[0][0],
            crate::Value::Object(_) | crate::Value::Record(_)
        ));
    }

    #[test]
    fn kept_statements_answer_like_new_ones_through_random_schema_changes() {
        for seed in 1..=3u64 {
            let mut state = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15);
            let mut random = |below: usize| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                (state >> 20) as usize % below
            };
            let (_dir, db) = mvcc_file();
            let connections = [db.connect().unwrap(), db.connect().unwrap()];
            let mut answered = 0;
            for step in 0..120 {
                let c = &connections[random(2)];
                let table = ["one", "two"][random(2)];
                let change = match random(22) {
                    0 => format!("CREATE TABLE {table}(a, b)"),
                    1 => format!("CREATE TABLE {table}(b, a, c DEFAULT 3)"),
                    2 => format!("CREATE TABLE {table}"),
                    3 => format!("DROP TABLE {table}"),
                    4 => format!("ALTER TABLE {table} ADD COLUMN d{step} DEFAULT {step}"),
                    5 => format!("CREATE INDEX {table}_a ON {table}(a)"),
                    6 => format!("DROP INDEX {table}_a"),
                    7 => "BEGIN".into(),
                    8 => "BEGIN CONCURRENT".into(),
                    9 | 10 => "ROLLBACK".into(),
                    11 | 12 => "COMMIT".into(),
                    13 => "SAVEPOINT s".into(),
                    14 => "ROLLBACK TO s".into(),
                    15 => "RELEASE s".into(),
                    16 => "PRAGMA wal_checkpoint(TRUNCATE)".into(),
                    17 => format!("CREATE TEMP TABLE {table}(t)"),
                    18 => format!("ALTER TABLE {table} RENAME COLUMN a TO e"),
                    _ => format!("INSERT INTO {table}(a, b) VALUES ({}, {step})", random(4)),
                };
                let _ = plain(c, &change);
                for (n, c) in connections.iter().enumerate() {
                    for sql in [
                        "SELECT * FROM one",
                        "SELECT * FROM two",
                        "SELECT b FROM one WHERE a = 1",
                        "SELECT count(*) FROM two",
                    ] {
                        let (from_kept, from_new) = both(c, sql, step);
                        assert_eq!(
                            from_kept, from_new,
                            "seed {seed} step {step} connection {n}: {sql} after {change}"
                        );
                        answered += usize::from(from_new.starts_with('['));
                    }
                }
            }
            assert!(answered > 100, "seed {seed}: {answered}");
        }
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
