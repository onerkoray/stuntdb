//! Turning the masked slice into a trueup plan of inserts.

use trueup_connect::{Connection, KeyRange};
use trueup_core::{Catalog, LogicalType, Profile, Table, TableName};
use trueup_plan::{Endpoint, Plan, PlanColumn, StepKind, TablePlan};
use trueup_sql::{Dialect, Statement};

use crate::read::TableSlice;
use crate::{Result, SubsetError};

/// The target table a source table is written to: same schema and name, or
/// the same name in the target's only matching schema (PostgreSQL
/// `public.customer` → SQLite `customer`).
pub fn target_table<'t>(target: &'t Catalog, source: &TableName) -> Result<&'t Table> {
    target
        .find(source)
        .or_else(|| target.find(&TableName::new(None, &source.name)))
        .ok_or_else(|| SubsetError::MissingTarget(source.clone()))
}

/// Target tables that already hold rows: inserting would collide or mix.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TargetCheck {
    pub nonempty: Vec<(TableName, u64)>,
}

pub async fn check_target(
    target: &mut Connection,
    target_catalog: &Catalog,
    source_catalog: &Catalog,
    slices: &[TableSlice],
) -> Result<TargetCheck> {
    let mut check = TargetCheck::default();
    for slice in slices {
        let table = target_table(target_catalog, &source_catalog.tables[slice.table].name)?;
        let key: Vec<String> = if table.primary_key.is_empty() {
            table.columns.iter().take(1).map(|c| c.name.clone()).collect()
        } else {
            table.primary_key.clone()
        };
        let rows = target.count(table, &key, &KeyRange::all()).await?;
        if rows > 0 {
            check.nonempty.push((table.name.clone(), rows));
        }
    }
    Ok(check)
}

/// One insert per chosen row, ordered by trueup against the target's
/// foreign keys.
pub fn to_plan(
    source_catalog: &Catalog,
    slices: &[TableSlice],
    target_catalog: &Catalog,
    source: Endpoint,
    target: Endpoint,
    created_at: String,
) -> Result<Plan> {
    let mut tables = Vec::new();
    for slice in slices {
        let src = &source_catalog.tables[slice.table];
        let dst = target_table(target_catalog, &src.name)?;
        // Key columns first: trueup's plans are keyed by their leading columns.
        let mut order: Vec<usize> = src.primary_key.iter().filter_map(|k| src.column_index(k)).collect();
        let key_len = order.len();
        let rest: Vec<usize> = (0..src.columns.len()).filter(|c| !order.contains(c)).collect();
        order.extend(rest);
        let mut picked = Vec::new();
        let mut columns = Vec::new();
        for c in order {
            // Generated values derive from inputs that may be masked: never
            // copy them, let the target compute its own.
            if src.columns[c].generated {
                continue;
            }
            let name = &src.columns[c].name;
            let Some(tc) = dst.column(name) else {
                return Err(SubsetError::MissingTargetColumn { table: dst.name.clone(), column: name.clone() });
            };
            if tc.generated {
                continue;
            }
            picked.push(c);
            columns.push(PlanColumn {
                name: tc.name.clone(),
                type_name: tc.type_name.clone(),
                identity_always: tc.identity_always,
            });
        }
        let mut plan = TablePlan::new(dst.name.clone(), columns, key_len);
        plan.inserts = slice.rows.iter().map(|row| picked.iter().map(|&c| row[c].clone()).collect()).collect();
        tables.push(plan);
    }
    let profile = if source.engine == target.engine { Profile::strict() } else { Profile::cross_engine() };
    // MySQL, MariaDB and SQL Server cannot defer, but the write switches
    // checks off around the inserts ([`cycle_guards`]), which is the same
    // promise to the planner: order matters only at commit.
    let checks_off = matches!(Dialect::from_engine(&target.engine), Some(Dialect::Mysql | Dialect::SqlServer));
    let mut relaxed;
    let catalog = if checks_off {
        relaxed = target_catalog.clone();
        for fk in relaxed.tables.iter_mut().flat_map(|t| t.foreign_keys.iter_mut()) {
            fk.deferrable = true;
        }
        &relaxed
    } else {
        target_catalog
    };
    Ok(Plan::build(source, target, profile, tables, catalog, created_at)?)
}

/// Statements that move PostgreSQL sequences (serial and identity columns)
/// past the copied keys, so the application's next insert does not collide
/// with a copied row. Other engines need none: SQLite and the rest take the
/// next value from the table.
pub fn sequence_resets(plan: &Plan, target_catalog: &Catalog, dialect: Dialect) -> Vec<Statement> {
    if dialect != Dialect::Postgres {
        return Vec::new();
    }
    let mut out = Vec::new();
    for tp in &plan.tables {
        let Some(table) = target_catalog.find(&tp.table) else { continue };
        let qualified = dialect.table(&table.name).replace('\'', "''");
        for col in &table.columns {
            if col.logical != LogicalType::Int || !tp.columns.iter().any(|c| c.name == col.name) {
                continue;
            }
            let name = col.name.replace('\'', "''");
            let ident = dialect.ident(&col.name);
            out.push(Statement {
                sql: format!(
                    "DO $stunt$ DECLARE s text := pg_get_serial_sequence('{qualified}', '{name}'); \
                     BEGIN IF s IS NOT NULL THEN \
                     PERFORM setval(s, GREATEST((SELECT max({ident}) FROM {}), 1)); END IF; END $stunt$",
                    dialect.table(&table.name)
                ),
                expected_rows: 0,
                kind: StepKind::Update,
                table: table.name.clone(),
                verify: None,
            });
        }
    }
    out
}

/// Statements before and after the inserts that let MySQL, MariaDB and
/// SQL Server load rows that reference each other in a cycle.
///
/// Those engines cannot defer foreign keys, so a department and its head
/// cannot be inserted in any order with checks on. Checks are switched off
/// around the inserts and back on after them; SQL Server re-validates every
/// constraint as it re-enables it (`WITH CHECK`), and on MySQL the
/// certificate's referential-integrity check has already proved the rows
/// whole. PostgreSQL and SQLite defer instead, through trueup's prologue.
pub fn cycle_guards(plan: &Plan, dialect: Dialect) -> (Vec<String>, Vec<Statement>) {
    let mut before = Vec::new();
    let mut after = Vec::new();
    if !plan.requires_deferred_constraints {
        return (before, after);
    }
    let step = |sql: String, table: &TableName| Statement {
        sql,
        expected_rows: 0,
        kind: StepKind::Update,
        table: table.clone(),
        verify: None,
    };
    match dialect {
        Dialect::Mysql => {
            if let Some(first) = plan.tables.first() {
                before.push("SET FOREIGN_KEY_CHECKS = 0".to_owned());
                after.push(step("SET FOREIGN_KEY_CHECKS = 1".to_owned(), &first.table));
            }
        }
        Dialect::SqlServer => {
            for tp in &plan.tables {
                let table = dialect.table(&tp.table);
                before.push(format!("ALTER TABLE {table} NOCHECK CONSTRAINT ALL"));
                after.push(step(format!("ALTER TABLE {table} WITH CHECK CHECK CONSTRAINT ALL"), &tp.table));
            }
        }
        Dialect::Postgres | Dialect::Sqlite => {}
    }
    (before, after)
}
