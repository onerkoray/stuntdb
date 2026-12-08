//! Foreign keys, declared and configured, as edges between catalog tables.

use stunt_core::Reference;
use trueup_core::{Catalog, Table, TableName};

use crate::{Result, SubsetError};

/// `child.child_cols → parent.parent_cols`, indices into the catalog.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edge {
    pub child: usize,
    pub child_cols: Vec<usize>,
    pub parent: usize,
    pub parent_cols: Vec<usize>,
    /// From `[[reference]]` rather than the schema.
    pub virtual_ref: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Graph {
    pub edges: Vec<Edge>,
}

/// Index of a table; unqualified names match any schema when unambiguous.
pub fn table_index(catalog: &Catalog, name: &TableName) -> Result<usize> {
    let found = catalog.find(name).ok_or_else(|| SubsetError::UnknownTable(name.clone()))?;
    Ok(catalog.tables.iter().position(|t| std::ptr::eq(t, found)).unwrap_or_default())
}

pub fn column_indices(table: &Table, names: &[String]) -> Result<Vec<usize>> {
    names
        .iter()
        .map(|n| table.column_index(n).ok_or_else(|| SubsetError::UnknownColumn(table.name.clone(), n.clone())))
        .collect()
}

impl Graph {
    pub fn build(catalog: &Catalog, references: &[Reference]) -> Result<Self> {
        let mut edges = Vec::new();
        for (child, table) in catalog.tables.iter().enumerate() {
            for fk in &table.foreign_keys {
                let ref_name = match (&fk.ref_table.schema, &table.name.schema) {
                    (None, Some(s)) => TableName::new(Some(s), &fk.ref_table.name),
                    _ => fk.ref_table.clone(),
                };
                // A key into a schema we did not read cannot be followed.
                let Ok(parent) = table_index(catalog, &ref_name) else { continue };
                edges.push(Edge {
                    child,
                    child_cols: column_indices(table, &fk.columns)?,
                    parent,
                    parent_cols: column_indices(&catalog.tables[parent], &fk.ref_columns)?,
                    virtual_ref: false,
                });
            }
        }
        for r in references {
            let child = table_index(catalog, &TableName::parse(&r.table))?;
            let parent = table_index(catalog, &TableName::parse(&r.ref_table))?;
            edges.push(Edge {
                child,
                child_cols: column_indices(&catalog.tables[child], &r.columns)?,
                parent,
                parent_cols: column_indices(&catalog.tables[parent], &r.ref_columns)?,
                virtual_ref: true,
            });
        }
        Ok(Self { edges })
    }

    pub fn parents_of(&self, table: usize) -> impl Iterator<Item = &Edge> {
        self.edges.iter().filter(move |e| e.child == table)
    }

    pub fn children_of(&self, table: usize) -> impl Iterator<Item = &Edge> {
        self.edges.iter().filter(move |e| e.parent == table)
    }
}
