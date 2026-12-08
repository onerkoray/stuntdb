//! Picks a referentially complete slice of a database, masks it, and turns
//! it into a trueup plan for the target.
//!
//! 1. **Roots** are read with the user's `WHERE` and `limit`.
//! 2. **Parents** of every chosen row are always added, so no foreign key in
//!    the copy points nowhere. Parents of parents follow, to the top.
//! 3. **Children** of root rows (and of children, `follow.children` levels
//!    deep) are added, so a customer arrives with their orders.
//! 4. **Masking** runs on the finished slice. A rule on a key column is
//!    carried to every column that references it, so joins survive.
//! 5. **Writing** is a trueup plan of inserts: trueup orders tables and rows
//!    by their foreign keys, breaks cycles with deferred constraints, and
//!    renders each engine's SQL.

mod graph;
mod mask;
mod read;
mod schema;
mod write;

pub use graph::{Edge, Graph};
pub use mask::{MaskObservations, MaskPlan, MaskedColumnReport, compact, mask_slices, plan_masks};
pub use read::{SubsetStats, TableSlice, subset};
pub use schema::{create_tables, created_name, map_type, plan_tables, render_ddl};
pub use write::{
    RefreshCounts, TargetCheck, check_target, cycle_guards, refresh_plan, sequence_resets, target_table, to_plan,
};

use trueup_core::TableName;

#[derive(Debug, thiserror::Error)]
pub enum SubsetError {
    #[error(transparent)]
    Connect(#[from] trueup_connect::ConnectError),
    #[error(transparent)]
    Plan(#[from] trueup_plan::PlanError),
    #[error(transparent)]
    Mask(#[from] stunt_mask::MaskError),
    #[error("table {0} is not in the source catalog")]
    UnknownTable(TableName),
    #[error("table {0} has no column {1}")]
    UnknownColumn(TableName, String),
    #[error("table {0} is not in the target; create the target schema first")]
    MissingTarget(TableName),
    #[error("column {table}.{column} is missing from the target")]
    MissingTargetColumn { table: TableName, column: String },
    #[error("cannot mask {table}.{column}")]
    MaskValue { table: TableName, column: String, source: stunt_mask::MaskError },
    #[error("{0}")]
    Invalid(String),
}

pub type Result<T, E = SubsetError> = std::result::Result<T, E>;
