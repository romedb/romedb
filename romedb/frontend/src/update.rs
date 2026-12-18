//! RomeQL field-path assignments are normalized before the stock SQL parser.
use crate::{quote, Document, Error, Result, Value};
use romeql_parser::{Kind, SetClauses, Token};
use std::borrow::Cow;

pub(crate) struct UpdateSyntax {
    pub sql: String,
    pub paths: Vec<Vec<String>>,
    pub unset: Vec<bool>,
}
fn word(t: &Token, s: &str) -> bool {
    t.kind == Kind::Word && t.text.eq_ignore_ascii_case(s)
}
fn path(tokens: &[Token]) -> Option<Vec<String>> {
    if tokens.is_empty() || tokens.len() % 2 == 0 {
        return None;
    }
    let mut path = Vec::new();
    for (i, t) in tokens.iter().enumerate() {
        if i % 2 == 0 {
            if !matches!(t.kind, Kind::Word | Kind::Identifier) {
                return None;
            }
            path.push(t.text.clone());
        } else if t.kind != Kind::Symbol || t.text != "." {
            return None;
        }
    }
    Some(path)
}
pub(crate) fn normalize(sql: &str) -> Result<Option<UpdateSyntax>> {
    let literals = expand_literals(sql)?;
    let sql = literals.as_ref();
    let tokens = romeql_parser::tokenize(sql)?;
    if tokens.first().is_none_or(|t| !word(t, "UPDATE")) {
        return Ok(None);
    }
    let Some(set) = tokens
        .iter()
        .position(|t| word(t, "SET") || word(t, "UNSET"))
    else {
        return Ok(None);
    };
    let mut unset = word(&tokens[set], "UNSET");
    let mut paths = Vec::new();
    let mut unset_paths = Vec::new();
    let mut assignments = Vec::new();
    let mut start = set + 1;
    let mut depth = 0;
    let mut end = tokens.len();
    for i in set + 1..=tokens.len() {
        let t = tokens.get(i);
        let slice = &tokens[start..i];
        let value_start = if unset {
            None
        } else {
            slice
                .iter()
                .position(|t| t.kind == Kind::Symbol && t.text == "=")
                .map(|eq| eq + 1)
        };
        let complete = if unset {
            !slice.is_empty()
        } else {
            value_start.is_some_and(|value| value < slice.len())
        };
        let next_clause =
            depth == 0 && complete && t.is_some_and(|t| word(t, "SET") || word(t, "UNSET"));
        let boundary = depth == 0
            && t.is_none_or(|t| {
                t.text == "," || t.text == ";" || word(t, "WHERE") || word(t, "RETURNING")
            });
        if boundary || next_clause {
            let (lhs, rhs) = if unset {
                (slice, "NULL")
            } else {
                let Some(value) = value_start.filter(|value| *value < slice.len()) else {
                    return Ok(None);
                };
                (
                    &slice[..value - 1],
                    &sql[slice[value].start..slice.last().expect("nonempty assignment").end],
                )
            };
            let Some(p) = path(lhs) else {
                return Ok(None);
            };
            assignments.push(format!("{} = {}", quote(&p.join(".")), rhs));
            paths.push(p);
            unset_paths.push(unset);
            if next_clause {
                unset = t.is_some_and(|t| word(t, "UNSET"));
                start = i + 1;
                continue;
            }
            if t.is_some_and(|t| t.text == ",") {
                start = i + 1;
            } else {
                end = i;
                break;
            }
        }
        if let Some(t) = t {
            if t.kind == Kind::Symbol {
                if t.text == "(" {
                    depth += 1;
                }
                if t.text == ")" {
                    depth -= 1;
                }
            }
        }
    }
    let target = &sql[tokens[0].end..tokens[set].start];
    let direct = match romeql_parser::parse(&format!("SELECT {}", target.trim())) {
        Ok(romeql_parser::Statement::SelectRecord(r)) => Some(r),
        _ => None,
    };
    let suffix_start = tokens.get(end).map_or(sql.len(), |t| t.start);
    let mut suffix = sql[suffix_start..].to_owned();
    let target = if let Some(record) = direct {
        if tokens.get(end).is_some_and(|t| word(t, "WHERE")) {
            return Err(Error::Unsupported(
                "direct UPDATE targets do not accept an additional WHERE".into(),
            ));
        }
        let key = match record.key {
            crate::Key::Integer(i) => i.to_string(),
            crate::Key::String(s) => format!("'{}'", s.replace('\'', "''")),
        };
        suffix = format!(
            "WHERE id = type::record('{}', {}) {}",
            record.table.replace('\'', "''"),
            key,
            suffix
        );
        quote(&record.table)
    } else {
        target.trim().into()
    };
    Ok(Some(UpdateSyntax {
        sql: format!(
            "UPDATE {} SET {} {}",
            target,
            assignments.join(", "),
            suffix
        ),
        paths,
        unset: unset_paths,
    }))
}
pub(crate) fn expand_literals(sql: &str) -> Result<Cow<'_, str>> {
    let may_assign = sql.contains(['[', '{'])
        && sql
            .as_bytes()
            .windows(3)
            .any(|word| word.eq_ignore_ascii_case(b"SET"));
    if !may_assign {
        return Ok(Cow::Borrowed(sql));
    }
    let tokens = romeql_parser::tokenize(sql)?;
    let mut clauses = SetClauses::default();
    let mut depth = 0usize;
    let mut out = String::new();
    let mut copied = 0;
    let mut i = 0;
    while i < tokens.len() {
        let t = &tokens[i];
        if depth == 0
            && clauses.open()
            && (symbol(t, "[") || symbol(t, "{"))
            && i > 0
            && symbol(&tokens[i - 1], "=")
        {
            romeql_parser::validate_delimiter_depth(&tokens)?;
            out.push_str(&sql[copied..t.start]);
            i = literal(sql, &tokens, i, &mut out)?;
            copied = tokens[i - 1].end;
            continue;
        }
        if t.kind == Kind::Symbol {
            match t.text.as_str() {
                "(" | "[" | "{" => depth += 1,
                ")" | "]" | "}" => depth = depth.saturating_sub(1),
                _ => {}
            }
        }
        if depth == 0 {
            clauses.next(t);
        }
        i += 1;
    }
    if copied == 0 {
        return Ok(Cow::Borrowed(sql));
    }
    out.push_str(&sql[copied..]);
    Ok(Cow::Owned(out))
}
fn literal(sql: &str, tokens: &[Token], open: usize, out: &mut String) -> Result<usize> {
    let array = tokens[open].text == "[";
    let close = if array { "]" } else { "}" };
    out.push_str(if array {
        "array::new("
    } else {
        "doc::from_entries(array::new("
    });
    let mut copied = tokens[open].end;
    let mut parentheses = 0usize;
    let mut key_next = !array;
    let mut i = open + 1;
    loop {
        let t = tokens
            .get(i)
            .ok_or_else(|| Error::Validation("an array or object value is not closed".into()))?;
        if parentheses == 0 && symbol(t, close) {
            out.push_str(&sql[copied..t.start]);
            out.push_str(match (array, key_next) {
                (true, _) => ")",
                (false, true) => "))",
                (false, false) => ")))",
            });
            return Ok(i + 1);
        }
        if parentheses == 0 && key_next {
            let named = t.kind == Kind::Word
                || (t.kind == Kind::Identifier && sql.as_bytes()[t.start] == b'"');
            if !named {
                return Err(Error::Validation(
                    "object keys use bare or double-quoted names".into(),
                ));
            }
            if tokens.get(i + 1).is_none_or(|colon| !symbol(colon, ":")) {
                return Err(Error::Validation("expected object colon".into()));
            }
            out.push_str(&sql[copied..t.start]);
            out.push_str("array::new('");
            out.push_str(&t.text.replace('\'', "''"));
            out.push_str("',");
            copied = tokens[i + 1].end;
            key_next = false;
            i += 2;
            continue;
        }
        if parentheses == 0 && symbol(t, ",") {
            out.push_str(&sql[copied..t.start]);
            if !array {
                out.push(')');
                key_next = true;
            }
            if tokens.get(i + 1).is_none_or(|next| !symbol(next, close)) {
                out.push(',');
            }
            copied = t.end;
            i += 1;
            continue;
        }
        if symbol(t, "[") || symbol(t, "{") {
            out.push_str(&sql[copied..t.start]);
            i = literal(sql, tokens, i, out)?;
            copied = tokens[i - 1].end;
            continue;
        }
        if symbol(t, "(") {
            parentheses += 1;
        }
        if symbol(t, ")") {
            parentheses = parentheses.saturating_sub(1);
        }
        i += 1;
    }
}
fn symbol(t: &Token, text: &str) -> bool {
    t.kind == Kind::Symbol && t.text == text
}
pub(crate) fn validate_targets(paths: &[Vec<String>]) -> Result<()> {
    for (i, path) in paths.iter().enumerate() {
        crate::validate_path(path)?;
        if path[0] == "id" {
            return Err(Error::Validation("id is immutable".into()));
        }
        if paths[..i]
            .iter()
            .any(|other| path.starts_with(other) || other.starts_with(path))
        {
            return Err(Error::Validation(
                "duplicate or overlapping assignment targets".into(),
            ));
        }
    }
    Ok(())
}
pub(crate) fn apply(doc: &mut Document, path: &[String], value: Option<Value>) -> Result<()> {
    let (last, parents) = path
        .split_last()
        .ok_or_else(|| Error::Validation("empty assignment path".into()))?;
    let mut fields = doc;
    for part in parents {
        if value.is_none() && !fields.contains_key(part) {
            return Ok(());
        }
        let parent = fields
            .entry(part.clone())
            .or_insert_with(|| Value::Object(Document::new()));
        if value.is_some() && matches!(parent, Value::Null) {
            *parent = Value::Object(Document::new());
        }
        match parent {
            Value::Object(object) => fields = object,
            _ if value.is_none() => return Ok(()),
            _ => {
                return Err(Error::Validation(format!(
                    "non-object assignment parent {part}"
                )))
            }
        }
    }
    if let Some(value) = value {
        fields.insert(last.clone(), value);
    } else {
        fields.remove(last);
    }
    Ok(())
}
