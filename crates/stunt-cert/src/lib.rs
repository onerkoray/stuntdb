//! The certificate: measured evidence that a copy is relationally intact and
//! carries no personal data, checked before anything is written.
//!
//! | Check | Fails when |
//! | --- | --- |
//! | `referential_integrity` | a foreign key, declared or configured, points at a row the copy lacks |
//! | `leak_scan` | a masked source value appears anywhere in the copy, as a whole cell or inside text |
//! | `unmasked_pii` | an unmasked column looks personal by name or by its values |
//! | `k_anonymity` | more than `max_below_k` of rows share their quasi-identifiers with fewer than `k-1` others |
//! | `format_validity` | a masked card, IBAN, identity number or e-mail fails its own validation |
//! | `uniqueness` | masking made two rows equal on a primary key or unique constraint |
//! | `consistency` | one source value got two different masks under one rule |
//! | `distribution` | a listed column's value shares drift more than `max_drift` from the source |
//!
//! Source values are never stored: the leak scan works on keyed digests.

pub mod detect;

use std::collections::{BTreeMap, HashMap, HashSet};

use serde::Serialize;
use stunt_core::{Certificate as Thresholds, Severity, split_column};
use stunt_mask::{Masker, Rule, check};
use stunt_subset::{Graph, MaskObservations, MaskPlan, TableSlice, compact};
use trueup_core::{Catalog, Value};

pub const FORMAT: &str = "stunt.certificate/1";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Pass,
    Warn,
    Fail,
    Skipped,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Finding {
    pub table: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub column: Option<String>,
    pub detail: String,
    pub count: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Check {
    pub name: &'static str,
    pub status: Status,
    pub summary: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub findings: Vec<Finding>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Certificate {
    pub format: &'static str,
    pub passed: bool,
    /// What the copy is in data-protection terms; see [`Classification`].
    pub classification: Classification,
    pub checks: Vec<Check>,
}

/// What a copy is in data-protection terms. Stunt never calls a copy
/// anonymous: anonymity (KVKK, the Turkish deletion and anonymisation
/// regulation's article 10; GDPR recital 26) means nobody can link the data
/// to a person even with other data, which no tool can prove about data it
/// cannot see the world around.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Classification {
    /// Keyed rules were used: whoever holds the key can recompute the mask
    /// of a known value. Still personal data.
    Pseudonymised,
    /// Only `null` and `const` rules: masked values carry nothing, but the
    /// unmasked columns may still identify people.
    MaskedWithoutKey,
    /// Nothing was masked: the copy is personal data as much as the source.
    NotMasked,
}

impl Classification {
    pub fn note(self) -> &'static str {
        match self {
            Classification::Pseudonymised => {
                "pseudonymised: whoever holds the masking key can link masked values to known ones; \
                 the copy is still personal data under KVKK and GDPR (see docs/kvkk.md)"
            }
            Classification::MaskedWithoutKey => {
                "masked without a key; unmasked columns may still identify people, so treat the copy \
                 as personal data unless shown otherwise (see docs/kvkk.md)"
            }
            Classification::NotMasked => "nothing was masked: the copy is personal data (see docs/kvkk.md)",
        }
    }

    fn of(masks: &MaskPlan) -> Self {
        if masks.rules.is_empty() {
            Classification::NotMasked
        } else if masks.rules.values().all(|r| matches!(r, Rule::Null | Rule::Const(_))) {
            Classification::MaskedWithoutKey
        } else {
            Classification::Pseudonymised
        }
    }
}

impl Certificate {
    pub fn failed(&self) -> impl Iterator<Item = &Check> {
        self.checks.iter().filter(|c| c.status == Status::Fail)
    }
}

/// Source value counts by `(table, column)`; `None` past the distinct-value limit.
pub type SourceCounts = BTreeMap<(usize, usize), Option<Vec<(Value, u64)>>>;

/// Everything the checks read.
#[derive(Debug)]
pub struct Inputs<'a> {
    pub catalog: &'a Catalog,
    pub graph: &'a Graph,
    /// The copy as it will be written: masked.
    pub slices: &'a [TableSlice],
    pub masks: &'a MaskPlan,
    pub observed: &'a MaskObservations,
    pub masker: Option<&'a Masker>,
    pub thresholds: &'a Thresholds,
    /// Source value counts for `thresholds.distribution`, by `(table, column)`;
    /// `None` when the column has too many distinct values to compare.
    pub source_counts: &'a SourceCounts,
}

fn key(values: &[&Value]) -> String {
    serde_json::to_string(values).unwrap_or_default()
}

fn column_name(catalog: &Catalog, t: usize, c: usize) -> (String, String) {
    (catalog.tables[t].name.to_string(), catalog.tables[t].columns[c].name.clone())
}

fn rows_of(slices: &[TableSlice], t: usize) -> &[Vec<Value>] {
    slices.iter().find(|s| s.table == t).map(|s| s.rows.as_slice()).unwrap_or_default()
}

/// Resolves `"table.column"` against the catalog.
fn resolve(catalog: &Catalog, spec: &str) -> Option<(usize, usize)> {
    let (table, column) = split_column(spec)?;
    let found = catalog.find(&table)?;
    let t = catalog.tables.iter().position(|x| std::ptr::eq(x, found))?;
    Some((t, found.column_index(&column)?))
}

pub fn certify(inputs: &Inputs<'_>) -> Certificate {
    let checks = vec![
        integrity(inputs),
        leak_scan(inputs),
        unmasked_pii(inputs),
        k_anonymity(inputs),
        format_validity(inputs),
        uniqueness(inputs),
        consistency(inputs),
        distribution(inputs),
    ];
    Certificate {
        format: FORMAT,
        passed: checks.iter().all(|c| c.status != Status::Fail),
        classification: Classification::of(inputs.masks),
        checks,
    }
}

fn verdict(findings: &[Finding], fail: Status) -> Status {
    if findings.is_empty() { Status::Pass } else { fail }
}

fn integrity(i: &Inputs<'_>) -> Check {
    let mut findings = Vec::new();
    let mut checked = 0u64;
    for e in &i.graph.edges {
        let parents: HashSet<String> = rows_of(i.slices, e.parent)
            .iter()
            .map(|r| key(&e.parent_cols.iter().map(|&c| &r[c]).collect::<Vec<_>>()))
            .collect();
        let mut dangling = 0;
        for row in rows_of(i.slices, e.child) {
            let vals: Vec<&Value> = e.child_cols.iter().map(|&c| &row[c]).collect();
            if vals.iter().any(|v| matches!(v, Value::Null)) {
                continue;
            }
            checked += 1;
            if !parents.contains(&key(&vals)) {
                dangling += 1;
            }
        }
        if dangling > 0 {
            let child = &i.catalog.tables[e.child];
            let cols: Vec<&str> = e.child_cols.iter().map(|&c| child.columns[c].name.as_str()).collect();
            findings.push(Finding {
                table: child.name.to_string(),
                column: Some(cols.join(", ")),
                detail: format!(
                    "points at {} rows missing from the copy{}",
                    i.catalog.tables[e.parent].name,
                    if e.virtual_ref { " (configured reference)" } else { "" }
                ),
                count: dangling,
            });
        }
    }
    Check {
        name: "referential_integrity",
        status: verdict(&findings, Status::Fail),
        summary: format!("{checked} reference(s) over {} foreign key(s) checked", i.graph.edges.len()),
        findings,
    }
}

/// Longest text searched inside, in characters; longer cells are searched
/// in their first part only.
const SEARCH_LIMIT: usize = 4096;

/// Whether a compact masked source value occurs anywhere inside `s`.
fn contains_original(i: &Inputs<'_>, masker: &Masker, s: &str) -> bool {
    let chars: Vec<char> = compact(s).chars().take(SEARCH_LIMIT).collect();
    let mut window = String::new();
    i.observed.search_lengths.iter().filter(|&&n| n <= chars.len()).any(|&n| {
        chars.windows(n).any(|w| {
            window.clear();
            window.extend(w);
            i.observed.searchable.contains(&masker.digest(&window))
        })
    })
}

fn leak_scan(i: &Inputs<'_>) -> Check {
    let Some(masker) = i.masker else {
        return Check {
            name: "leak_scan",
            status: Status::Skipped,
            summary: "nothing is masked".into(),
            findings: Vec::new(),
        };
    };
    let public: HashSet<(usize, usize)> = i.thresholds.public.iter().filter_map(|s| resolve(i.catalog, s)).collect();
    let mut findings = Vec::new();
    let mut cells = 0u64;
    let mut skipped = Vec::new();
    for slice in i.slices {
        let table = &i.catalog.tables[slice.table];
        for (c, col) in table.columns.iter().enumerate() {
            if public.contains(&(slice.table, c)) {
                skipped.push(format!("{}.{}", table.name, col.name));
                continue;
            }
            let generated_names =
                matches!(i.masks.rules.get(&(slice.table, c)), Some(Rule::FirstName | Rule::LastName | Rule::FullName));
            let mut hits = 0u64;
            for row in &slice.rows {
                let Value::Text(s) = &row[c] else { continue };
                cells += 1;
                // A name rule's output can be a real name by coincidence.
                if generated_names && stunt_mask::is_generated_name(s) {
                    continue;
                }
                let whole = s.chars().count() >= 5 && i.observed.originals.contains(&masker.digest(s));
                let inside = !whole && !i.observed.searchable.is_empty() && contains_original(i, masker, s);
                if whole || inside {
                    hits += 1;
                }
            }
            if hits > 0 {
                findings.push(Finding {
                    table: table.name.to_string(),
                    column: Some(col.name.clone()),
                    detail: "holds masked source values".into(),
                    count: hits,
                });
            }
        }
    }
    Check {
        name: "leak_scan",
        status: verdict(&findings, Status::Fail),
        summary: if skipped.is_empty() {
            format!("{cells} text cell(s) checked against {} masked source value(s)", i.observed.originals.len())
        } else {
            format!(
                "{cells} text cell(s) checked against {} masked source value(s); public, not scanned: {}",
                i.observed.originals.len(),
                skipped.join(", ")
            )
        },
        findings,
    }
}

fn unmasked_pii(i: &Inputs<'_>) -> Check {
    let not_pii: HashSet<(usize, usize)> = i.thresholds.not_pii.iter().filter_map(|s| resolve(i.catalog, s)).collect();
    let mut findings = Vec::new();
    let mut columns = 0;
    for slice in i.slices {
        let table = &i.catalog.tables[slice.table];
        for (c, col) in table.columns.iter().enumerate() {
            if i.masks.rules.contains_key(&(slice.table, c)) || not_pii.contains(&(slice.table, c)) {
                continue;
            }
            columns += 1;
            let mut kinds: BTreeMap<detect::Kind, usize> = BTreeMap::new();
            let mut present = 0usize;
            for row in &slice.rows {
                if matches!(row[c], Value::Null) {
                    continue;
                }
                present += 1;
                if let Some(k) = detect::classify(&row[c]) {
                    *kinds.entry(k).or_default() += 1;
                }
            }
            let by_value = kinds
                .iter()
                .max_by_key(|(_, n)| **n)
                .filter(|(_, n)| **n >= detect::MIN_HITS && **n as f64 >= detect::MIN_SHARE * present as f64);
            let reason = match by_value {
                Some((k, n)) => Some((k.label(), *n as u64)),
                None if detect::name_hint(&col.name) && present > 0 => {
                    Some((detect::Kind::Name.label(), present as u64))
                }
                None => None,
            };
            if let Some((label, count)) = reason {
                findings.push(Finding {
                    table: table.name.to_string(),
                    column: Some(col.name.clone()),
                    detail: format!("unmasked; looks like {label}"),
                    count,
                });
            }
        }
    }
    let fail = match i.thresholds.unmasked_pii {
        Severity::Fail => Status::Fail,
        Severity::Warn => Status::Warn,
    };
    Check {
        name: "unmasked_pii",
        status: verdict(&findings, fail),
        summary: format!("{columns} unmasked column(s) inspected by name and value"),
        findings,
    }
}

fn k_anonymity(i: &Inputs<'_>) -> Check {
    let mut by_table: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    let mut unknown = Vec::new();
    for spec in &i.thresholds.quasi_identifiers {
        match resolve(i.catalog, spec) {
            Some((t, c)) => by_table.entry(t).or_default().push(c),
            None => unknown.push(spec.clone()),
        }
    }
    if by_table.is_empty() && unknown.is_empty() {
        return Check {
            name: "k_anonymity",
            status: Status::Skipped,
            summary: "no quasi-identifiers configured".into(),
            findings: Vec::new(),
        };
    }
    let k = i.thresholds.k;
    let mut findings: Vec<Finding> = unknown
        .into_iter()
        .map(|spec| Finding { table: spec, column: None, detail: "quasi-identifier not found".into(), count: 0 })
        .collect();
    let mut summary = Vec::new();
    for (t, cols) in by_table {
        let rows = rows_of(i.slices, t);
        let mut groups: HashMap<String, u64> = HashMap::new();
        for r in rows {
            *groups.entry(key(&cols.iter().map(|&c| &r[c]).collect::<Vec<_>>())).or_default() += 1;
        }
        let below: u64 = groups.values().filter(|&&n| (n as usize) < k).sum();
        let share = if rows.is_empty() { 0.0 } else { below as f64 / rows.len() as f64 };
        let names: Vec<&str> = cols.iter().map(|&c| i.catalog.tables[t].columns[c].name.as_str()).collect();
        summary.push(format!(
            "{}: {:.1}% of {} row(s) below k={k}",
            i.catalog.tables[t].name,
            share * 100.0,
            rows.len()
        ));
        if share > i.thresholds.max_below_k {
            findings.push(Finding {
                table: i.catalog.tables[t].name.to_string(),
                column: Some(names.join(", ")),
                detail: format!(
                    "{:.1}% of rows are in groups smaller than {k}; allowed {:.1}%",
                    share * 100.0,
                    i.thresholds.max_below_k * 100.0
                ),
                count: below,
            });
        }
    }
    Check { name: "k_anonymity", status: verdict(&findings, Status::Fail), summary: summary.join("; "), findings }
}

fn format_validity(i: &Inputs<'_>) -> Check {
    let mut findings = Vec::new();
    let mut checked = 0u64;
    for (&(t, c), rule) in &i.masks.rules {
        let valid: fn(&str) -> bool = match rule {
            Rule::Luhn => |s| s.chars().filter(char::is_ascii_digit).count() < 13 || check::luhn(s),
            Rule::Iban => check::iban,
            Rule::Tckn => check::tckn,
            Rule::Email(_) => check::email,
            _ => continue,
        };
        let mut bad = 0;
        for row in rows_of(i.slices, t) {
            let text = match &row[c] {
                Value::Text(s) => s.clone(),
                Value::Int(n) => n.to_string(),
                _ => continue,
            };
            checked += 1;
            if !valid(&text) {
                bad += 1;
            }
        }
        if bad > 0 {
            let (table, column) = column_name(i.catalog, t, c);
            findings.push(Finding {
                table,
                column: Some(column),
                detail: format!("invalid after `{rule}`"),
                count: bad,
            });
        }
    }
    Check {
        name: "format_validity",
        status: verdict(&findings, Status::Fail),
        summary: format!("{checked} masked value(s) validated"),
        findings,
    }
}

/// Masks are a hash at heart: two different source values can land on the
/// same masked value. On a key or unique column that would fail the write
/// (or, without the constraint on the target, silently merge two people).
fn uniqueness(i: &Inputs<'_>) -> Check {
    let mut findings = Vec::new();
    let mut checked = 0;
    for slice in i.slices {
        let table = &i.catalog.tables[slice.table];
        let sets = std::iter::once(&table.primary_key).chain(&table.unique).filter(|cols| !cols.is_empty());
        for cols in sets {
            let positions: Vec<usize> = cols.iter().filter_map(|c| table.column_index(c)).collect();
            if !positions.iter().any(|&c| i.masks.rules.contains_key(&(slice.table, c))) {
                continue;
            }
            checked += 1;
            let mut seen = HashSet::new();
            let mut duplicates = 0u64;
            for row in &slice.rows {
                let vals: Vec<&Value> = positions.iter().map(|&c| &row[c]).collect();
                // NULLs never collide under SQL's unique rules.
                if vals.iter().any(|v| matches!(v, Value::Null)) {
                    continue;
                }
                if !seen.insert(key(&vals)) {
                    duplicates += 1;
                }
            }
            if duplicates > 0 {
                findings.push(Finding {
                    table: table.name.to_string(),
                    column: Some(cols.join(", ")),
                    detail: "masked values collide on a unique key; use a longer mask (email:12, hash:32)".into(),
                    count: duplicates,
                });
            }
        }
    }
    Check {
        name: "uniqueness",
        status: verdict(&findings, Status::Fail),
        summary: format!("{checked} masked unique key(s) checked for collisions"),
        findings,
    }
}

fn consistency(i: &Inputs<'_>) -> Check {
    let findings: Vec<Finding> = i
        .observed
        .conflicts
        .iter()
        .map(|(&(t, c), &n)| {
            let (table, column) = column_name(i.catalog, t, c);
            Finding { table, column: Some(column), detail: "same source value, different mask".into(), count: n as u64 }
        })
        .collect();
    Check {
        name: "consistency",
        status: verdict(&findings, Status::Fail),
        summary: format!("{} masked column(s); equal source values must mask equally", i.masks.rules.len()),
        findings,
    }
}

fn distribution(i: &Inputs<'_>) -> Check {
    if i.thresholds.distribution.is_empty() {
        return Check {
            name: "distribution",
            status: Status::Skipped,
            summary: "no columns listed".into(),
            findings: Vec::new(),
        };
    }
    let mut findings = Vec::new();
    let mut summary = Vec::new();
    for spec in &i.thresholds.distribution {
        let Some((t, c)) = resolve(i.catalog, spec) else {
            findings.push(Finding { table: spec.clone(), column: None, detail: "column not found".into(), count: 0 });
            continue;
        };
        if i.masks.rules.contains_key(&(t, c)) {
            summary.push(format!("{spec}: masked, not compared"));
            continue;
        }
        let Some(Some(source)) = i.source_counts.get(&(t, c)) else {
            summary.push(format!("{spec}: too many distinct values, not compared"));
            continue;
        };
        let total: u64 = source.iter().map(|(_, n)| n).sum();
        let rows = rows_of(i.slices, t);
        let mut copy: HashMap<String, u64> = HashMap::new();
        for r in rows {
            *copy.entry(key(&[&r[c]])).or_default() += 1;
        }
        let mut tvd = 0.0;
        let mut seen = HashSet::new();
        for (v, n) in source {
            let k = key(&[v]);
            let p = *n as f64 / total.max(1) as f64;
            let q = copy.get(&k).copied().unwrap_or(0) as f64 / rows.len().max(1) as f64;
            tvd += (p - q).abs();
            seen.insert(k);
        }
        tvd += copy
            .iter()
            .filter(|(k, _)| !seen.contains(*k))
            .map(|(_, &n)| n as f64 / rows.len().max(1) as f64)
            .sum::<f64>();
        tvd /= 2.0;
        summary.push(format!("{spec}: drift {tvd:.3}"));
        if tvd > i.thresholds.max_drift {
            let (table, column) = column_name(i.catalog, t, c);
            findings.push(Finding {
                table,
                column: Some(column),
                detail: format!("value shares drift {tvd:.3} from the source; allowed {:.3}", i.thresholds.max_drift),
                count: rows.len() as u64,
            });
        }
    }
    Check { name: "distribution", status: verdict(&findings, Status::Fail), summary: summary.join("; "), findings }
}
