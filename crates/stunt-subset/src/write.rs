//! Turning the masked slice into a trueup plan of inserts.

use trueup_connect::{Connection, KeyRange};
use trueup_core::{Catalog, Profile, Table, TableName};
use trueup_plan::{Endpoint, Plan, PlanColumn, TablePlan};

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
    Ok(Plan::build(source, target, profile, tables, target_catalog, created_at)?)
}
