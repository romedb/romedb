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

#[cfg(test)]
mod tests {
    use crate::{CancellationToken, Connection, Database, EngineValue, Parameters};
    use serde_json::{json, Value};

    fn connection() -> Connection {
        Database::open(":memory:").unwrap().connect().unwrap()
    }

    fn write(c: &Connection, statements: Value) -> crate::Result<Value> {
        let body = json!({"readOnly": false, "statements": statements}).to_string();
        let answer = c.execute_atomic_owner_request(&body, &CancellationToken::new())?;
        Ok(serde_json::from_str(&answer).unwrap())
    }

    fn row(sql: &str, id: i64) -> Value {
        json!({"sql": sql, "params": {"$i": {"type": "Integer", "value": id.to_string()}}})
    }

    fn count(c: &Connection, table: &str) -> i64 {
        let result = c
            .execute(&format!("SELECT count(*) FROM {table}"), &Parameters::new())
            .unwrap();
        match &result.rows[0][0] {
            crate::Value::Integer(count) => *count,
            other => panic!("{other:?}"),
        }
    }

    fn plain(c: &Connection, sql: &str) {
        c.execute(sql, &Parameters::new()).unwrap();
    }

    fn is_known_native(c: &Connection, sql: &str) -> bool {
        c.known_texts
            .get(sql)
            .is_some_and(|facts| facts.native_names.is_some())
    }

    const INSERT: &str = "INSERT INTO t(id) VALUES ($i)";

    #[test]
    fn a_repeated_native_write_reports_each_change_and_binds_its_own_values() {
        let c = connection();
        plain(&c, "CREATE TABLE t(id INTEGER PRIMARY KEY, n INTEGER)");
        let insert = "INSERT INTO t(id) VALUES ($i) RETURNING id, n";
        let answer = write(&c, json!([row(insert, 1), row(insert, 2), row(insert, 3)])).unwrap();
        assert!(is_known_native(&c, insert));
        for (i, result) in answer["results"].as_array().unwrap().iter().enumerate() {
            assert_eq!(result["affected"], "1", "{result}");
            assert_eq!(result["columns"], json!(["id", "n"]));
            assert_eq!(result["rows"].as_array().unwrap().len(), 1);
            assert!(result["rows"][0][0]
                .to_string()
                .contains(&(i + 1).to_string()));
        }
        let delete = "DELETE FROM t WHERE id >= $i";
        let answer = write(&c, json!([row(delete, 9), row(delete, 2), row(delete, 1)])).unwrap();
        let affected: Vec<_> = answer["results"]
            .as_array()
            .unwrap()
            .iter()
            .map(|result| result["affected"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(affected, ["0", "2", "1"]);
        // A parameter that is left out is NULL again, not the value before it.
        write(&c, json!([row(INSERT, 7), {"sql": INSERT, "params": {}}])).unwrap();
        assert_eq!(count(&c, "t"), 2);
        let unknown = json!({"sql": INSERT, "params": {"$x": {"type": "Null"}}});
        let failed = write(&c, json!([row(INSERT, 20), unknown]));
        assert!(
            matches!(failed, Err(crate::Error::Parameter(_))),
            "{failed:?}"
        );
        assert_eq!(count(&c, "t"), 2);
    }

    #[test]
    fn a_known_text_follows_the_table_when_it_becomes_a_collection() {
        let c = connection();
        plain(&c, "CREATE TABLE t(id INTEGER PRIMARY KEY)");
        let sql = "INSERT INTO t(n) VALUES ($i)";
        plain(&c, "DROP TABLE t");
        plain(&c, "CREATE TABLE t(n INTEGER)");
        write(&c, json!([row(sql, 1), row(sql, 2)])).unwrap();
        assert!(is_known_native(&c, sql));
        plain(&c, "DROP TABLE t");
        plain(&c, "CREATE TABLE t");
        write(&c, json!([row(sql, 3)])).unwrap();
        let rows = c.execute("SELECT * FROM t", &Parameters::new()).unwrap();
        let crate::Value::Object(document) = &rows.rows[0][0] else {
            panic!("expected a document");
        };
        assert_eq!(document["n"], crate::Value::Integer(3));
    }

    #[test]
    fn a_schema_change_between_two_uses_in_one_request_is_seen() {
        let c = connection();
        plain(&c, "CREATE TABLE t(id INTEGER PRIMARY KEY)");
        let all = "INSERT INTO t VALUES ($i)";
        let failed = write(
            &c,
            json!([
                row(all, 1),
                {"sql": "ALTER TABLE t ADD COLUMN b INTEGER"},
                row(all, 2)
            ]),
        );
        let error = failed.unwrap_err().to_string();
        assert!(error.contains("2 columns but 1 values"), "{error}");
        assert_eq!(count(&c, "t"), 0);
        // The failed request also undid the new column.
        write(&c, json!([row(all, 1), row(all, 2)])).unwrap();
        assert_eq!(count(&c, "t"), 2);
    }

    #[test]
    fn a_failed_statement_leaves_the_text_usable() {
        let c = connection();
        plain(&c, "CREATE TABLE t(id INTEGER PRIMARY KEY)");
        let failed = write(&c, json!([row(INSERT, 1), row(INSERT, 2), row(INSERT, 1)]));
        assert_eq!(failed.unwrap_err().code(), "RDB_CONSTRAINT");
        assert_eq!(count(&c, "t"), 0);
        write(&c, json!([row(INSERT, 1), row(INSERT, 2)])).unwrap();
        assert_eq!(count(&c, "t"), 2);
    }

    #[test]
    fn managed_names_stay_refused_for_a_repeated_text() {
        let c = connection();
        for _ in 0..2 {
            let sql = "INSERT INTO __romedb_catalog VALUES ('x', $i)";
            assert!(write(&c, json!([row(sql, 1)])).is_err());
        }
    }

    #[test]
    fn an_endpoint_deleted_in_the_same_request_is_missing_for_the_next_edge() {
        let c = connection();
        plain(&c, "CREATE TABLE people");
        plain(&c, "CREATE EDGE TABLE knows FROM people TO people");
        for name in ["a", "b"] {
            plain(&c, &format!("INSERT INTO people {{ id: people:{name} }}"));
        }
        let relate = json!({"sql": "RELATE people:a -> knows -> people:b"});
        write(&c, json!([relate, relate, relate])).unwrap();
        assert_eq!(count(&c, "knows"), 3);
        plain(&c, "DELETE FROM knows");
        let failed = write(
            &c,
            json!([
                relate,
                {"sql": "DELETE FROM knows"},
                {"sql": "DELETE people:b"},
                relate
            ]),
        );
        assert!(failed.unwrap_err().to_string().contains("does not exist"));
        assert_eq!((count(&c, "knows"), count(&c, "people")), (0, 2));
    }

    #[test]
    fn a_rolled_back_catalog_change_is_forgotten() {
        let c = connection();
        plain(&c, "CREATE TABLE docs");
        c.atomic(|| {
            assert!(c.catalog("docs")?.indexes.is_empty());
            let undone: crate::Result<()> = c.atomic(|| {
                plain(&c, "CREATE INDEX docs_n ON docs(n)");
                assert_eq!(c.catalog("docs")?.indexes.len(), 1);
                Err(crate::Error::Validation("undo".into()))
            });
            assert!(undone.is_err());
            assert!(c.catalog("docs")?.indexes.is_empty());
            // A direct change of the stored definition is seen as well.
            c.run(
                "DELETE FROM __romedb_catalog WHERE name = ?1",
                &[EngineValue::Text("docs".into())],
            )?;
            assert!(matches!(c.catalog("docs"), Err(crate::Error::NotFound(_))));
            assert!(!c.collection_names()?.contains("docs"));
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn known_texts_stay_within_their_bounds() {
        let c = connection();
        plain(&c, "CREATE TABLE t(id INTEGER PRIMARY KEY, s TEXT)");
        for i in 0..200 {
            let literal = "x".repeat(20_000);
            let sql = format!("INSERT INTO t VALUES ({i}, '{literal}')");
            write(&c, json!([{"sql": sql}])).unwrap();
        }
        let texts = c.known_texts.lock();
        assert!(texts.facts.len() <= super::MOST_TEXTS && texts.bytes <= super::MOST_BYTES);
        assert_eq!(
            texts.bytes,
            texts.facts.keys().map(String::len).sum::<usize>()
        );
    }
}
