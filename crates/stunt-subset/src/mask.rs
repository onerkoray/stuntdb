//! Resolving masking rules to catalog columns and applying them.

use std::collections::BTreeMap;

use serde::Serialize;
use stunt_core::MaskedColumn;
use stunt_mask::{Masker, Rule};
use trueup_core::Catalog;

use crate::graph::{Graph, table_index};
use crate::read::TableSlice;
use crate::{Result, SubsetError};

/// `(table, column) → rule`, after carrying rules along foreign keys.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MaskPlan {
    pub rules: BTreeMap<(usize, usize), Rule>,
    /// Columns that got their rule from a key they reference or that
    /// references them.
    pub carried: BTreeMap<(usize, usize), (usize, usize)>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct MaskedColumnReport {
    pub table: String,
    pub column: String,
    pub rule: String,
    /// `table.column` this rule was carried from, if not configured here.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub carried_from: Option<String>,
    pub values: usize,
}

/// Resolves configured rules and spreads each across the foreign keys it
/// touches: masking `customer.id` without masking `orders.customer_id` the
/// same way would orphan every order.
pub fn plan_masks(catalog: &Catalog, graph: &Graph, columns: &[MaskedColumn]) -> Result<MaskPlan> {
    let mut plan = MaskPlan::default();
    for m in columns {
        let t = table_index(catalog, &m.table)?;
        let c = catalog.tables[t]
            .column_index(&m.column)
            .ok_or_else(|| SubsetError::UnknownColumn(catalog.tables[t].name.clone(), m.column.clone()))?;
        plan.rules.insert((t, c), m.rule.clone());
    }
    loop {
        let mut changed = false;
        for e in &graph.edges {
            for (&cc, &pc) in e.child_cols.iter().zip(&e.parent_cols) {
                let child = (e.child, cc);
                let parent = (e.parent, pc);
                match (plan.rules.get(&child).cloned(), plan.rules.get(&parent).cloned()) {
                    (Some(a), Some(b)) if a != b => {
                        let name = |(t, c): (usize, usize)| {
                            format!("{}.{}", catalog.tables[t].name, catalog.tables[t].columns[c].name)
                        };
                        return Err(SubsetError::Invalid(format!(
                            "{} is masked with `{a}` but references {}, masked with `{b}`; joins need one rule",
                            name(child),
                            name(parent)
                        )));
                    }
                    (Some(rule), None) => {
                        plan.rules.insert(parent, rule);
                        plan.carried.insert(parent, child);
                        changed = true;
                    }
                    (None, Some(rule)) => {
                        plan.rules.insert(child, rule);
                        plan.carried.insert(child, parent);
                        changed = true;
                    }
                    _ => {}
                }
            }
        }
        if !changed {
            return Ok(plan);
        }
    }
}

/// Masks `slices` in place with `plan`.
pub fn mask_slices(
    catalog: &Catalog,
    plan: &MaskPlan,
    masker: &Masker,
    slices: &mut [TableSlice],
) -> Result<Vec<MaskedColumnReport>> {
    let mut report = Vec::new();
    for (&(t, c), rule) in &plan.rules {
        let table = &catalog.tables[t];
        let mut values = 0;
        if let Some(slice) = slices.iter_mut().find(|s| s.table == t) {
            for row in &mut slice.rows {
                let masked = masker.apply(rule, &row[c]).map_err(|source| SubsetError::MaskValue {
                    table: table.name.clone(),
                    column: table.columns[c].name.clone(),
                    source,
                })?;
                if !matches!(row[c], trueup_core::Value::Null) {
                    values += 1;
                }
                row[c] = masked;
            }
        }
        report.push(MaskedColumnReport {
            table: table.name.to_string(),
            column: table.columns[c].name.clone(),
            rule: rule.to_string(),
            carried_from: plan
                .carried
                .get(&(t, c))
                .map(|&(ft, fc)| format!("{}.{}", catalog.tables[ft].name, catalog.tables[ft].columns[fc].name)),
            values,
        });
    }
    Ok(report)
}
