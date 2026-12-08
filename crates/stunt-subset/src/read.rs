//! Reading the slice: roots, then parents and children wave by wave.

use std::collections::{BTreeMap, HashMap, HashSet};

use futures_util::TryStreamExt;
use serde::Serialize;
use stunt_core::Config;
use trueup_connect::{Connection, KeyRange};
use trueup_core::{Catalog, Table, TableName, Value};
use trueup_sql::Dialect;

use crate::Result;
use crate::graph::{Graph, column_indices, table_index};

/// Keys per point read; keeps each statement a reasonable size.
const KEY_BATCH: usize = 400;

/// The chosen rows of one table, in catalog column order.
#[derive(Clone, Debug, PartialEq)]
pub struct TableSlice {
    pub table: usize,
    pub rows: Vec<Vec<Value>>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct SubsetStats {
    /// Point reads issued against the source.
    pub reads: usize,
    /// Waves of parent/child expansion after the roots.
    pub waves: usize,
}

/// (table, columns, child depth) → keys to read.
type Requests = BTreeMap<(usize, Vec<usize>, Option<usize>), Vec<Vec<Value>>>;

#[derive(Clone, Copy)]
struct Item {
    table: usize,
    row: usize,
    /// Child depth when reached from a root downwards; `None` when reached
    /// as somebody's parent (its children are not wanted).
    down: Option<usize>,
}

struct State<'c> {
    catalog: &'c Catalog,
    rows: Vec<Vec<Vec<Value>>>,
    /// Row identity → (index, downward depth).
    seen: Vec<HashMap<String, (usize, Option<usize>)>>,
    /// Keys already requested, per (table, columns).
    asked: HashMap<(usize, Vec<usize>), HashSet<String>>,
    stats: SubsetStats,
}

fn ident(values: &[&Value]) -> String {
    serde_json::to_string(values).unwrap_or_default()
}

/// Identity columns: the primary key, or every column without one.
fn identity_columns(table: &Table) -> Vec<usize> {
    if table.primary_key.is_empty() {
        (0..table.columns.len()).collect()
    } else {
        column_indices(table, &table.primary_key).unwrap_or_default()
    }
}

impl State<'_> {
    /// Adds rows; returns the ones that need expanding.
    fn add(&mut self, table: usize, rows: Vec<Vec<Value>>, down: Option<usize>) -> Vec<Item> {
        let id_cols = identity_columns(&self.catalog.tables[table]);
        let mut out = Vec::new();
        for row in rows {
            let id = ident(&id_cols.iter().map(|&c| &row[c]).collect::<Vec<_>>());
            match self.seen[table].get_mut(&id) {
                Some((index, depth)) => {
                    // Reached downwards for the first time, or less deep than
                    // before: its children are now wanted.
                    let better = match (down, *depth) {
                        (Some(_), None) => true,
                        (Some(d), Some(old)) => d < old,
                        _ => false,
                    };
                    if better {
                        *depth = down;
                        out.push(Item { table, row: *index, down });
                    }
                }
                None => {
                    let index = self.rows[table].len();
                    self.rows[table].push(row);
                    self.seen[table].insert(id, (index, down));
                    out.push(Item { table, row: index, down });
                }
            }
        }
        out
    }
}

/// Columns in scan order: `key` first, then the rest; and the permutation
/// back to catalog order.
fn scan_columns(table: &Table, key: &[usize]) -> (Vec<String>, Vec<usize>) {
    let mut order: Vec<usize> = key.to_vec();
    order.extend((0..table.columns.len()).filter(|c| !key.contains(c)));
    let names = order.iter().map(|&c| table.columns[c].name.clone()).collect();
    let mut back = vec![0; order.len()];
    for (pos, &c) in order.iter().enumerate() {
        back[c] = pos;
    }
    (names, back)
}

/// A predicate keeping the first `limit` rows by key that match `filter`,
/// so the database stops reading there instead of streaming every match.
/// Written as a correlated `EXISTS` over a derived table: that shape works on
/// every engine, composite keys included (SQL Server has no row-value `IN`,
/// MySQL no `LIMIT` inside an `IN` subquery).
fn limited(dialect: Dialect, table: &Table, key: &[usize], filter: Option<&str>, limit: usize) -> String {
    let name = dialect.table(&table.name);
    let cols: Vec<String> = key.iter().map(|&c| dialect.ident(&table.columns[c].name)).collect();
    let list = cols.join(", ");
    let filter = filter.map(|f| format!(" WHERE ({f})")).unwrap_or_default();
    let inner = match dialect {
        Dialect::SqlServer => format!("SELECT TOP ({limit}) {list} FROM {name}{filter} ORDER BY {list}"),
        _ => format!("SELECT {list} FROM {name}{filter} ORDER BY {list} LIMIT {limit}"),
    };
    let join: Vec<String> = cols.iter().map(|c| format!("stunt_root.{c} = {name}.{c}")).collect();
    format!("EXISTS (SELECT 1 FROM ({inner}) stunt_root WHERE {})", join.join(" AND "))
}

async fn read(conn: &mut Connection, table: &Table, key: &[usize], range: KeyRange) -> Result<Vec<Vec<Value>>> {
    let (names, back) = scan_columns(table, key);
    let stream = conn.scan(table, &names, key.len(), &range).await?;
    let rows: Vec<Vec<Value>> = stream.try_collect().await?;
    Ok(rows.into_iter().map(|r| back.iter().map(|&p| r[p].clone()).collect()).collect())
}

/// Reads the subset `config` describes from `source`.
pub async fn subset(
    source: &mut Connection,
    catalog: &Catalog,
    graph: &Graph,
    config: &Config,
) -> Result<(Vec<TableSlice>, SubsetStats)> {
    let n = catalog.tables.len();
    let mut st = State {
        catalog,
        rows: vec![Vec::new(); n],
        seen: vec![HashMap::new(); n],
        asked: HashMap::new(),
        stats: SubsetStats::default(),
    };
    let skip: HashSet<usize> =
        config.follow.skip.iter().map(|s| table_index(catalog, &TableName::parse(s))).collect::<Result<_>>()?;

    let mut wave = Vec::new();
    for root in &config.roots {
        let t = table_index(catalog, &TableName::parse(&root.table))?;
        let table = &catalog.tables[t];
        let key = identity_columns(table);
        let filter = match root.limit {
            Some(limit) => Some(limited(source.dialect(), table, &key, root.filter.as_deref(), limit)),
            None => root.filter.as_ref().map(|f| format!("({f})")),
        };
        let range = filter.map(KeyRange::filtered).unwrap_or_default();
        let mut rows = read(source, table, &key, range).await?;
        st.stats.reads += 1;
        if let Some(limit) = root.limit {
            // The database already stopped at `limit`; this only guards
            // against an engine ordering keys differently than the subquery.
            rows.truncate(limit);
        }
        wave.extend(st.add(t, rows, Some(0)));
    }

    while !wave.is_empty() {
        st.stats.waves += 1;
        // (table, columns, depth) → keys, in a stable order.
        let mut requests: Requests = BTreeMap::new();
        for item in &wave {
            let row = &st.rows[item.table][item.row];
            for e in graph.parents_of(item.table) {
                let vals: Vec<Value> = e.child_cols.iter().map(|&c| row[c].clone()).collect();
                // MATCH SIMPLE: any NULL means the row references nothing.
                if vals.iter().any(|v| matches!(v, Value::Null)) {
                    continue;
                }
                requests.entry((e.parent, e.parent_cols.clone(), None)).or_default().push(vals);
            }
            let Some(depth) = item.down else { continue };
            if depth >= config.follow.children {
                continue;
            }
            for e in graph.children_of(item.table) {
                if skip.contains(&e.child) {
                    continue;
                }
                let vals: Vec<Value> = e.parent_cols.iter().map(|&c| row[c].clone()).collect();
                if vals.iter().any(|v| matches!(v, Value::Null)) {
                    continue;
                }
                requests.entry((e.child, e.child_cols.clone(), Some(depth + 1))).or_default().push(vals);
            }
        }
        let mut next = Vec::new();
        for ((t, cols, down), keys) in requests {
            let asked = st.asked.entry((t, cols.clone())).or_default();
            let mut fresh = Vec::new();
            for k in keys {
                if asked.insert(ident(&k.iter().collect::<Vec<_>>())) {
                    fresh.push(k);
                }
            }
            for batch in fresh.chunks(KEY_BATCH) {
                let rows = read(source, &catalog.tables[t], &cols, KeyRange::keys(batch.to_vec())).await?;
                st.stats.reads += 1;
                next.extend(st.add(t, rows, down));
            }
        }
        wave = next;
    }

    let slices = st
        .rows
        .into_iter()
        .enumerate()
        .filter(|(_, rows)| !rows.is_empty())
        .map(|(table, rows)| TableSlice { table, rows })
        .collect();
    Ok((slices, st.stats))
}
