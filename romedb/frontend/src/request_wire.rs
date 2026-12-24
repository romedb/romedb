use std::fmt;

type Result<T> = std::result::Result<T, RequestError>;
type Error = RequestError;
use serde::{Deserialize, Deserializer};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};

pub const MAX_SEQUENCE: u64 = 9_007_199_254_740_990;
pub const MAX_REQUEST_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_REQUEST_STATEMENTS: usize = 256;
pub const MAX_RESULT_ROWS: usize = 10_000;
pub const MAX_RESULT_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_RESPONSE_BYTES: usize = 16 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RequestResultLimits {
    pub rows: usize,
    pub bytes: usize,
}

impl RequestResultLimits {
    pub const EARLIER: Self = Self {
        rows: 1000,
        bytes: 256 * 1024,
    };
    pub const LARGEST: Self = Self {
        rows: MAX_RESULT_ROWS,
        bytes: MAX_RESULT_BYTES,
    };

    pub fn declared(rows: usize, bytes: usize) -> Self {
        Self {
            rows: rows.min(MAX_RESULT_ROWS),
            bytes: bytes.min(MAX_RESULT_BYTES),
        }
    }
}

impl Default for RequestResultLimits {
    fn default() -> Self {
        Self::EARLIER
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RequestEnvelope {
    pub request_id: String,
    pub after_sequence: u64,
    #[serde(default, deserialize_with = "present")]
    pub if_sequence: Option<u64>,
    #[serde(default, deserialize_with = "present")]
    pub read_version: Option<u8>,
    pub statements: Vec<RequestStatement>,
    #[serde(default, deserialize_with = "present")]
    pub work_limits: Option<RequestWorkLimits>,
    #[serde(skip)]
    pub result_limits: RequestResultLimits,
    #[serde(skip)]
    pub from_owner: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RequestStatement {
    pub sql: String,
    #[serde(default)]
    pub params: BTreeMap<String, Value>,
}

#[derive(Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RequestWorkLimits {
    #[serde(default, deserialize_with = "present")]
    pub rows_read: Option<u64>,
    #[serde(default, deserialize_with = "present")]
    pub row_mutations: Option<u64>,
    #[serde(default, deserialize_with = "present")]
    pub vm_steps: Option<u64>,
}

impl RequestEnvelope {
    pub fn parse(body: &str, read_only: bool) -> Result<Self> {
        let request = Self::decode(body, read_only)?;
        request.budget()?;
        Ok(request)
    }

    /// A request whose budget is `RequestBudget::for_owner`.
    pub fn parse_from_owner(body: &str, read_only: bool) -> Result<Self> {
        let mut request = Self::decode(body, read_only)?;
        request.from_owner = true;
        Ok(request)
    }

    fn decode(body: &str, read_only: bool) -> Result<Self> {
        if body.len() > MAX_REQUEST_BYTES {
            return Err(Error::new("RDB_LIMIT", "request exceeds 8 MiB"));
        }
        let request: Self = crate::decode_wire_json(body)?;
        if request.request_id.is_empty()
            || request.request_id.len() > 80
            || !request
                .request_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
            || request.after_sequence > MAX_SEQUENCE
            || request
                .if_sequence
                .is_some_and(|n| n < request.after_sequence || n > MAX_SEQUENCE)
            || request.statements.is_empty()
            || request.statements.len() > MAX_REQUEST_STATEMENTS
        {
            return Err(Error::new(
                "RDB_VALIDATION",
                "invalid request identity, sequence or statement count",
            ));
        }
        if (read_only && (request.read_version != Some(2) || request.if_sequence.is_some()))
            || (!read_only && request.read_version.is_some())
        {
            return Err(Error::new(
                "RDB_VALIDATION",
                "reads require readVersion 2 without ifSequence; writes omit readVersion",
            ));
        }
        Ok(request)
    }

    pub fn prepare(&self, read_only: bool) -> Result<Vec<PreparedRequestStatement<'_>>> {
        Ok(prepare_statements(&self.statements, read_only)?)
    }

    pub fn budget(&self) -> Result<crate::RequestBudget> {
        let limits = self.work_limits.unwrap_or_default();
        let budget = if self.from_owner {
            crate::RequestBudget::for_owner(&limits)
        } else {
            crate::RequestBudget::new(
                limits.rows_read.unwrap_or(1_000_000),
                limits.row_mutations.unwrap_or(100_000),
                limits.vm_steps.unwrap_or(10_000_000),
            )?
        };
        Ok(budget.with_result_limits(self.result_limits))
    }
}

pub struct PreparedRequestStatement<'a> {
    pub sql: &'a str,
    pub params: crate::Parameters,
    pub kind: crate::RequestStatementKind,
}

fn present<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    de: D,
) -> std::result::Result<Option<T>, D::Error> {
    T::deserialize(de).map(Some)
}

#[derive(Debug)]
pub struct RequestError {
    pub code: String,
    pub message: String,
}

impl RequestError {
    pub fn new(code: &str, message: &str) -> Self {
        Self {
            code: code.into(),
            message: message.chars().take(2048).collect(),
        }
    }
}
impl fmt::Display for RequestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for RequestError {}
impl From<crate::Error> for RequestError {
    fn from(error: crate::Error) -> Self {
        Self::new(error.code(), &error.to_string())
    }
}

pub(crate) fn prepare_statements(
    statements: &[RequestStatement],
    read_only: bool,
) -> crate::Result<Vec<PreparedRequestStatement<'_>>> {
    check_statement_count(statements.len())?;
    let mut kinds = HashMap::new();
    statements
        .iter()
        .map(|statement| {
            let sql = statement.sql.as_str();
            let kind = match kinds.get(sql) {
                Some(kind) => *kind,
                None => {
                    let kind = crate::Connection::request_statement_kind(sql)?;
                    kinds.insert(sql, kind);
                    kind
                }
            };
            prepare_statement(sql, kind, statement.params.clone(), read_only)
        })
        .collect()
}

/// `prepare_statements` for a request that is not used again, so its parameters
/// are moved. The connection may know the statement texts already.
pub(crate) fn take_statements<'a>(
    connection: &crate::Connection,
    statements: &'a mut [RequestStatement],
    read_only: bool,
) -> crate::Result<Vec<PreparedRequestStatement<'a>>> {
    check_statement_count(statements.len())?;
    statements
        .iter_mut()
        .map(|statement| {
            let params = std::mem::take(&mut statement.params);
            let kind = connection.known_statement_kind(&statement.sql)?;
            prepare_statement(&statement.sql, kind, params, read_only)
        })
        .collect()
}

fn check_statement_count(count: usize) -> crate::Result<()> {
    if count == 0 || count > MAX_REQUEST_STATEMENTS {
        return Err(crate::Error::Validation(
            "request requires 1..256 statements".into(),
        ));
    }
    Ok(())
}

fn prepare_statement(
    sql: &str,
    kind: crate::RequestStatementKind,
    params: BTreeMap<String, Value>,
    read_only: bool,
) -> crate::Result<PreparedRequestStatement<'_>> {
    if read_only
        && matches!(
            kind,
            crate::RequestStatementKind::Write | crate::RequestStatementKind::Schema
        )
    {
        return Err(crate::Error::Unsupported(
            "fresh reads cannot execute writes or schema changes".into(),
        ));
    }
    let params = params
        .into_iter()
        .map(
            |(key, value)| match crate::Value::from_portable_value(value) {
                Ok(value) => Ok((key, value)),
                Err(crate::Error::Encoding(error)) => Err(crate::Error::Validation(format!(
                    "parameter {key} is not a portable value: {error}"
                ))),
                Err(error) => Err(error),
            },
        )
        .collect::<crate::Result<_>>()?;
    Ok(PreparedRequestStatement { sql, params, kind })
}
