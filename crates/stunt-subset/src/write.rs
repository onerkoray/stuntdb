//! Turning the masked slice into a trueup plan of inserts.

use trueup_connect::{Connection, KeyRange};
use trueup_core::row::{RowComparator, RowOutcome};
use trueup_core::{Catalog, LogicalType, Profile, Table, TableName};
use trueup_plan::{Endpoint, Plan, PlanColumn, StepKind, TablePlan, Update};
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

/// What `--refresh` will change on the target.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RefreshCounts {
    pub inserts: usize,
    pub updates: usize,
    pub deletes: usize,
    pub unchanged: usize,
}

/// A copy without its generated columns: they are never written, so they
/// are never compared either.
fn written_columns(table: &Table) -> Table {
    Table { columns: table.columns.iter().filter(|c| !c.generated).cloned().collect(), ..table.clone() }
}

fn key_text(key: &[trueup_core::Value]) -> String {
    serde_json::to_string(key).unwrap_or_default()
}

/// Brings an existing copy up to date with a fresh slice, writing only the
/// difference. Masks are deterministic, so a source row that did not change
/// masks to the same values and costs nothing; rows that left the slice are
/// deleted, rows that joined it inserted, changed rows updated in the
/// columns that changed. Values are compared the way trueup compares them,
/// so a copy across engines refreshes to zero changes when nothing moved.
pub async fn refresh_plan(
    target: &mut Connection,
    source_catalog: &Catalog,
    slices: &[TableSlice],
    target_catalog: &Catalog,
    source: Endpoint,
    target_end: Endpoint,
    created_at: String,
) -> Result<(Plan, RefreshCounts)> {
    // Every engine reads the copy under one snapshot (MySQL requires it).
    target.begin_snapshot().await?;
    let planned =
        refresh_in_snapshot(target, source_catalog, slices, target_catalog, source, target_end, created_at).await;
    let ended = target.end_snapshot().await;
    let planned = planned?;
    ended?;
    Ok(planned)
}

async fn refresh_in_snapshot(
    target: &mut Connection,
    source_catalog: &Catalog,
    slices: &[TableSlice],
    target_catalog: &Catalog,
    source: Endpoint,
    target_end: Endpoint,
    created_at: String,
) -> Result<(Plan, RefreshCounts)> {
    // Strict only where types are copied verbatim (PostgreSQL and SQLite to
    // themselves). Elsewhere a created schema may widen a type (MySQL and SQL
    // Server catalogs carry no precision), and a decimal's scale or a
    // timestamp's precision must not read as a change.
    let verbatim = source.engine == target_end.engine
        && matches!(Dialect::from_engine(&source.engine), Some(Dialect::Postgres | Dialect::Sqlite));
    let profile = if verbatim { Profile::strict() } else { Profile::cross_engine() };
    let mut counts = RefreshCounts::default();
    let mut tables = Vec::new();
    for (t, src_full) in source_catalog.tables.iter().enumerate() {
        let Ok(dst_full) = target_table(target_catalog, &src_full.name) else { continue };
        let (src, dst) = (written_columns(src_full), written_columns(dst_full));
        let cmp = RowComparator::new(&src, &dst, None, &profile)
            .map_err(|e| SubsetError::Invalid(format!("cannot refresh {}: {e}", dst.name)))?;
        let names = cmp.column_names();
        let key_len = cmp.key_len();
        // Slice rows, projected to the comparator's column order.
        let full_positions: Vec<usize> = names.iter().filter_map(|n| src_full.column_index(n)).collect();
        let fresh: Vec<Vec<trueup_core::Value>> = slices
            .iter()
            .find(|s| s.table == t)
            .map(|s| s.rows.iter().map(|r| full_positions.iter().map(|&p| r[p].clone()).collect()).collect())
            .unwrap_or_default();
        let stream = target.scan(&dst, &names, key_len, &KeyRange::all()).await?;
        let current: Vec<Vec<trueup_core::Value>> = futures_util::TryStreamExt::try_collect(stream).await?;
        let mut by_key: std::collections::HashMap<String, usize> =
            current.iter().enumerate().map(|(i, r)| (key_text(&cmp.key(r)), i)).collect();
        let columns = names
            .iter()
            .filter_map(|n| dst.column(n))
            .map(|c| PlanColumn {
                name: c.name.clone(),
                type_name: c.type_name.clone(),
                identity_always: c.identity_always,
            })
            .collect();
        let mut plan = TablePlan::new(dst.name.clone(), columns, key_len);
        let mut failures = vec![0u64; names.len()];
        for row in fresh {
            match by_key.remove(&key_text(&cmp.key(&row))) {
                None => plan.inserts.push(row),
                Some(i) => match cmp.compare(&row, &current[i], &mut failures) {
                    RowOutcome::Equal => counts.unchanged += 1,
                    RowOutcome::Changed(changed) => {
                        plan.updates.push(Update { old: current[i].clone(), new: row, changed })
                    }
                },
            }
        }
        let mut gone: Vec<usize> = by_key.into_values().collect();
        gone.sort_unstable();
        plan.deletes = gone.into_iter().map(|i| current[i].clone()).collect();
        counts.inserts += plan.inserts.len();
        counts.updates += plan.updates.len();
        counts.deletes += plan.deletes.len();
        if !(plan.inserts.is_empty() && plan.updates.is_empty() && plan.deletes.is_empty()) {
            tables.push(plan);
        }
    }
    let checks_off = matches!(Dialect::from_engine(&target_end.engine), Some(Dialect::Mysql | Dialect::SqlServer));
    let mut relaxed = target_catalog.clone();
    if checks_off {
        for fk in relaxed.tables.iter_mut().flat_map(|t| t.foreign_keys.iter_mut()) {
            fk.deferrable = true;
        }
    }
    Ok((Plan::build(source, target_end, profile, tables, &relaxed, created_at)?, counts))
}
