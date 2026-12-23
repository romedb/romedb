//! Plain field paths that go on after a record link, such as `p.author.name`.
//!
//! Stored-field accessors run inside engine callbacks, which must not read the
//! database. An accessor that meets a link asks the active scope for the linked
//! document. If the scope does not hold it, the accessor notes the reference and
//! returns null, and the statement is incomplete. The caller then fetches the
//! noted references in batches and runs the statement again, until no reference
//! is missing. Because the accessor itself follows the link, this works in every
//! clause: filters, joins, grouping, ordering and nested expressions.
//!
//! Without an active scope, for example in a CHECK or an index key, a path stops
//! at a link as before.
use crate::{links, Connection, Error, Result, Value};
use std::{cell::RefCell, collections::BTreeMap};

/// Statement runs that may each find more links. Every run follows all links of
/// one depth, except where a LIMIT or EXISTS stops the scan early.
pub(crate) const MAX_ROUNDS: usize = 64;

#[derive(Default)]
struct Links {
    documents: BTreeMap<String, Value>,
    pending: BTreeMap<String, Value>,
    overflow: bool,
    /// Fail instead of noting a missing document: the statement writes, so it
    /// cannot run twice.
    complete: bool,
}

thread_local! {
    static ACTIVE: RefCell<Option<Links>> = const { RefCell::new(None) };
}

pub(crate) struct Scope {
    previous: Option<Links>,
    bytes: links::FetchBudget,
}
impl Scope {
    pub(crate) fn enter() -> Self {
        Self {
            previous: ACTIVE.with(|active| active.borrow_mut().replace(Links::default())),
            bytes: links::FetchBudget {
                used: 0,
                limit: links::MAX_FETCH_BYTES,
            },
        }
    }
    /// All links are loaded; another missing one is an error from now on.
    pub(crate) fn complete(&self) {
        with(|links| links.complete = true);
    }
    /// Read the noted references. Call it in the snapshot of the next run.
    pub(crate) fn fetch(&mut self, connection: &Connection) -> Result<links::FetchMetrics> {
        let (pending, overflow) = with(|links| {
            (
                std::mem::take(&mut links.pending),
                std::mem::take(&mut links.overflow),
            )
        })
        .unwrap_or_default();
        if overflow {
            return Err(Error::Limit(format!(
                "query follows more than {} different record links; use JOIN",
                links::MAX_FETCH_REFERENCES
            )));
        }
        let references = pending.values().cloned().collect::<Vec<_>>();
        let (values, metrics) = connection.fetch_records_profiled(&references)?;
        for value in &values {
            self.bytes.charge(value)?;
        }
        with(|links| links.documents.extend(pending.into_keys().zip(values)));
        Ok(metrics)
    }
}
impl Drop for Scope {
    fn drop(&mut self) {
        let previous = self.previous.take();
        ACTIVE.with(|active| *active.borrow_mut() = previous);
    }
}

fn with<T>(f: impl FnOnce(&mut Links) -> T) -> Option<T> {
    ACTIVE.with(|active| active.borrow_mut().as_mut().map(f))
}

/// Whether the running statement met a link whose document is not loaded.
pub(crate) fn incomplete() -> bool {
    with(|links| links.overflow || !links.pending.is_empty()).unwrap_or(false)
}

/// The value at `path` when the path crosses a link, or `None` when it does not
/// or no scope is active. Called only after the plain lookup found nothing.
pub(crate) fn follow(bytes: &[u8], path: &[String]) -> Result<Option<Value>> {
    if path.len() < 2 || !ACTIVE.with(|active| active.borrow().is_some()) {
        return Ok(None);
    }
    let Some((link, steps)) = crate::value::link_in_path(bytes, path)? else {
        return Ok(None);
    };
    with(|links| links.walk(&link, &path[steps..])).transpose()
}

/// The value at `path` in the record that the whole value links to.
pub(crate) fn follow_value(bytes: &[u8], path: &[String]) -> Result<Option<Value>> {
    if !ACTIVE.with(|active| active.borrow().is_some()) {
        return Ok(None);
    }
    match Value::decode(bytes)? {
        link @ Value::Record(_) => with(|links| links.walk(&link, path)).transpose(),
        _ => Ok(None),
    }
}

impl Links {
    fn walk(&mut self, link: &Value, path: &[String]) -> Result<Value> {
        let Value::Record(record) = link else {
            unreachable!("link value")
        };
        let mut record = record.clone();
        record.table = crate::canonical(&record.table)?;
        let key = serde_json::to_string(&record)?;
        let next = match self.documents.get(&key) {
            Some(document) => {
                let mut value = document;
                let mut next = None;
                for (step, name) in path.iter().enumerate() {
                    value = match value {
                        Value::Object(fields) => fields.get(name).unwrap_or(&Value::Null),
                        Value::Record(_) => {
                            next = Some((value.clone(), step));
                            break;
                        }
                        _ => &Value::Null,
                    };
                }
                match next {
                    Some(next) => next,
                    None => return Ok(value.clone()),
                }
            }
            None if self.complete => {
                return Err(Error::Validation(
                    "a linked record changed while the statement was reading it; try again".into(),
                ))
            }
            None => {
                if self.documents.len() + self.pending.len() < links::MAX_FETCH_REFERENCES
                    || self.pending.contains_key(&key)
                {
                    self.pending.insert(key, link.clone());
                } else {
                    self.overflow = true;
                }
                return Ok(Value::Null);
            }
        };
        // Every link takes at least one step of the path, so this ends.
        self.walk(&next.0, &path[next.1..])
    }
}
