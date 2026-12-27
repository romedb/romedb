//! Subqueries in `FROM` that read columns of an outer query.
use crate::{Error, Result};
use turso_core::WalkControl;
use turso_parser::ast::*;

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Move {
    /// Only the subqueries that name a table of an outer query, as in `t.id`.
    NamesOuterTable,
    All,
}

pub(crate) fn is_unknown_name(error: &Error) -> bool {
    let text = error.to_string();
    text.contains("no such table: ") || text.contains("no such column: ")
}

/// Writes each `FROM` subquery of an expression subquery as a `WITH` query, which can read outer
/// columns. Returns `None` when there is nothing to change.
pub(crate) fn from_subqueries_as_with_queries(sql: &str, which: Move) -> Result<Option<String>> {
    let text = sql.to_ascii_lowercase();
    if text.matches("select").count() < 3 {
        return Ok(None);
    }
    let Ok(mut command) = crate::select::parsed(sql) else {
        return Ok(None);
    };
    let (Cmd::Stmt(Stmt::Select(select))
    | Cmd::Explain(Stmt::Select(select))
    | Cmd::ExplainQueryPlan {
        stmt: Stmt::Select(select),
        ..
    }) = &mut command
    else {
        return Ok(None);
    };
    let mut prefix = String::from("from_subquery");
    while text.contains(&prefix) {
        prefix.push('_');
    }
    let mut rewrite = Rewrite {
        which,
        prefix,
        count: 0,
    };
    rewrite.select(select, None)?;
    Ok((rewrite.count > 0).then(|| command.to_string()))
}

struct Rewrite {
    which: Move,
    prefix: String,
    count: usize,
}

impl Rewrite {
    /// `outer` has the tables of the outer queries, or `None` outside an expression.
    fn select(&mut self, select: &mut Select, outer: Option<&[String]>) -> Result<()> {
        if let Some(with) = &mut select.with {
            for cte in &mut with.ctes {
                self.select(&mut cte.select, outer)?;
            }
        }
        let can_move = !select.with.as_ref().is_some_and(|with| with.recursive);
        let mut queries = Vec::new();
        let mut visible = outer.unwrap_or_default().to_vec();
        let parts = std::iter::once(&mut select.body.select).chain(
            select
                .body
                .compounds
                .iter_mut()
                .map(|part| &mut part.select),
        );
        for part in parts {
            if let OneSelect::Select {
                from: Some(from), ..
            } = part
            {
                self.from(from, outer, can_move, &mut queries)?;
                visible.extend(tables_of(from));
            }
        }
        expressions_of(select, &mut |expr| {
            nested_queries(expr, &mut |inner| self.select(inner, Some(&visible)))
        })?;
        if !queries.is_empty() {
            select
                .with
                .get_or_insert_with(|| With {
                    recursive: false,
                    ctes: Vec::new(),
                })
                .ctes
                .extend(queries);
        }
        Ok(())
    }

    fn from(
        &mut self,
        from: &mut FromClause,
        outer: Option<&[String]>,
        can_move: bool,
        queries: &mut Vec<CommonTableExpr>,
    ) -> Result<()> {
        let tables = std::iter::once(&mut from.select)
            .chain(from.joins.iter_mut().map(|join| &mut join.table));
        for table in tables {
            match table.as_mut() {
                SelectTable::Select(select, alias) => {
                    self.select(select, outer)?;
                    let Some(outer) = outer.filter(|_| can_move) else {
                        continue;
                    };
                    if self.which == Move::NamesOuterTable && !names_table(select, outer)? {
                        continue;
                    }
                    self.count += 1;
                    let name = Name::exact(format!("{}_{}", self.prefix, self.count));
                    queries.push(CommonTableExpr {
                        tbl_name: name.clone(),
                        columns: Vec::new(),
                        materialized: Materialized::Any,
                        select: select.clone(),
                    });
                    let name = QualifiedName {
                        db_name: None,
                        name,
                        alias: None,
                    };
                    **table = SelectTable::Table(name, alias.take(), None);
                }
                SelectTable::Sub(from, _) => self.from(from, outer, can_move, queries)?,
                SelectTable::TableCall(..) | SelectTable::Table(..) => {}
            }
        }
        Ok(())
    }
}

/// Replaces the columns of a table that the query does not have itself.
pub(crate) fn replace_columns_with_null(select: &mut Select, table: &str) -> Result<bool> {
    let mut replaced = false;
    if let Some(with) = &mut select.with {
        for cte in &mut with.ctes {
            replaced |= replace_columns_with_null(&mut cte.select, table)?;
        }
    }
    let mut is_own_table = false;
    let parts = std::iter::once(&mut select.body.select).chain(
        select
            .body
            .compounds
            .iter_mut()
            .map(|part| &mut part.select),
    );
    for part in parts {
        if let OneSelect::Select {
            from: Some(from), ..
        } = part
        {
            is_own_table |= tables_of(from).iter().any(|name| name == table);
            replaced |= replace_columns_in_from(from, table)?;
        }
    }
    if is_own_table {
        return Ok(replaced);
    }
    expressions_of(select, &mut |expr| {
        turso_core::walk_expr_mut(expr, &mut |expr| {
            if matches!(expr, Expr::Qualified(name, _) | Expr::DoublyQualified(_, name, _)
                if name.as_str().eq_ignore_ascii_case(table))
            {
                *expr = Expr::Literal(Literal::Null);
                replaced = true;
            }
            Ok(WalkControl::Continue)
        })?;
        nested_queries(expr, &mut |inner| {
            replaced |= replace_columns_with_null(inner, table)?;
            Ok(())
        })
    })?;
    Ok(replaced)
}

fn replace_columns_in_from(from: &mut FromClause, table: &str) -> Result<bool> {
    let mut replaced = false;
    for source in
        std::iter::once(&mut from.select).chain(from.joins.iter_mut().map(|join| &mut join.table))
    {
        replaced |= match source.as_mut() {
            SelectTable::Select(select, _) => replace_columns_with_null(select, table)?,
            SelectTable::Sub(from, _) => replace_columns_in_from(from, table)?,
            SelectTable::TableCall(..) | SelectTable::Table(..) => false,
        };
    }
    Ok(replaced)
}

fn tables_of(from: &FromClause) -> Vec<String> {
    let mut names = Vec::new();
    for table in std::iter::once(&from.select).chain(from.joins.iter().map(|join| &join.table)) {
        let name = match table.as_ref() {
            SelectTable::Table(name, alias, _) | SelectTable::TableCall(name, _, alias) => {
                Some(alias.as_ref().map_or(&name.name, |alias| alias.name()))
            }
            SelectTable::Select(_, alias) => alias.as_ref().map(|alias| alias.name()),
            SelectTable::Sub(from, alias) => {
                names.extend(tables_of(from));
                alias.as_ref().map(|alias| alias.name())
            }
        };
        names.extend(name.map(|name| name.as_str().to_ascii_lowercase()));
    }
    names
}

/// Whether the query names one of the tables and has no table with that name itself.
fn names_table(select: &mut Select, tables: &[String]) -> Result<bool> {
    let mut found = false;
    if let Some(with) = &mut select.with {
        for cte in &mut with.ctes {
            found |= names_table(&mut cte.select, tables)?;
        }
    }
    let mut own = Vec::new();
    let parts = std::iter::once(&mut select.body.select).chain(
        select
            .body
            .compounds
            .iter_mut()
            .map(|part| &mut part.select),
    );
    for part in parts {
        if let OneSelect::Select {
            from: Some(from), ..
        } = part
        {
            own.extend(tables_of(from));
            found |= from_names_table(from, tables)?;
        }
    }
    let tables = tables
        .iter()
        .filter(|table| !own.contains(table))
        .cloned()
        .collect::<Vec<_>>();
    expressions_of(select, &mut |expr| {
        turso_core::walk_expr_mut(expr, &mut |expr| {
            if let Expr::Qualified(name, _)
            | Expr::DoublyQualified(_, name, _)
            | Expr::Id(name)
            | Expr::Name(name) = expr
            {
                found |= tables.contains(&name.as_str().to_ascii_lowercase());
            }
            Ok(WalkControl::Continue)
        })?;
        nested_queries(expr, &mut |inner| {
            found |= names_table(inner, &tables)?;
            Ok(())
        })
    })?;
    Ok(found)
}

fn from_names_table(from: &mut FromClause, tables: &[String]) -> Result<bool> {
    let mut found = false;
    for table in
        std::iter::once(&mut from.select).chain(from.joins.iter_mut().map(|join| &mut join.table))
    {
        found |= match table.as_mut() {
            SelectTable::Select(select, _) => names_table(select, tables)?,
            SelectTable::Sub(from, _) => from_names_table(from, tables)?,
            SelectTable::TableCall(..) | SelectTable::Table(..) => false,
        };
    }
    Ok(found)
}

fn expressions_of(
    select: &mut Select,
    visit: &mut dyn FnMut(&mut Expr) -> Result<()>,
) -> Result<()> {
    let parts = std::iter::once(&mut select.body.select).chain(
        select
            .body
            .compounds
            .iter_mut()
            .map(|part| &mut part.select),
    );
    for part in parts {
        match part {
            OneSelect::Select {
                columns,
                from,
                where_clause,
                group_by,
                ..
            } => {
                for column in columns {
                    if let ResultColumn::Expr(expr, _) = column {
                        visit(expr)?;
                    }
                }
                if let Some(from) = from {
                    from_expressions(from, visit)?;
                }
                if let Some(expr) = where_clause {
                    visit(expr)?;
                }
                if let Some(group_by) = group_by {
                    for expr in group_by.exprs.iter_mut().chain(&mut group_by.having) {
                        visit(expr)?;
                    }
                }
            }
            OneSelect::Values(rows) => {
                for expr in rows.iter_mut().flatten() {
                    visit(expr)?;
                }
            }
        }
    }
    for column in &mut select.order_by {
        visit(&mut column.expr)?;
    }
    Ok(())
}

fn from_expressions(
    from: &mut FromClause,
    visit: &mut dyn FnMut(&mut Expr) -> Result<()>,
) -> Result<()> {
    for table in
        std::iter::once(&mut from.select).chain(from.joins.iter_mut().map(|join| &mut join.table))
    {
        match table.as_mut() {
            SelectTable::TableCall(_, args, _) => {
                for expr in args {
                    visit(expr)?;
                }
            }
            SelectTable::Sub(from, _) => from_expressions(from, visit)?,
            SelectTable::Select(..) | SelectTable::Table(..) => {}
        }
    }
    for join in &mut from.joins {
        if let Some(JoinConstraint::On(expr)) = &mut join.constraint {
            visit(expr)?;
        }
    }
    Ok(())
}

fn nested_queries(expr: &mut Expr, visit: &mut dyn FnMut(&mut Select) -> Result<()>) -> Result<()> {
    let mut failed = None;
    turso_core::walk_expr_mut(expr, &mut |expr| {
        if let Expr::Subquery(select) | Expr::Exists(select) | Expr::InSelect { rhs: select, .. } =
            expr
        {
            if let Err(error) = visit(select) {
                failed = Some(error);
            }
        }
        Ok(WalkControl::Continue)
    })?;
    failed.map_or(Ok(()), Err)
}
