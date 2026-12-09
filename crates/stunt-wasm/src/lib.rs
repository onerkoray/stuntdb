//! # stunt-wasm
//!
//! Stunt in the browser. A dropped SQLite file is opened in memory inside
//! WebAssembly, subset, masked and certified by the same code the CLI runs,
//! and the masked copy is handed back as a new SQLite file. Nothing leaves
//! the machine: there is no server, and the masking key never leaves the
//! page.
//!
//! [`copy`] is target-independent so it can be tested natively; the
//! `wasm_bindgen` export wraps it for JavaScript.

use std::collections::BTreeMap;

use serde::Serialize;
use stunt_cert::{Certificate, Inputs, certify};
use stunt_core::{Config, split_column};
use stunt_mask::Masker;
use stunt_subset::{
    Graph, MaskObservations, MaskedColumnReport, mask_slices, plan_masks, plan_tables, render_ddl, subset, to_plan,
};
use trueup_connect::Connection;
use trueup_plan::Endpoint;
use trueup_sql::Dialect;

/// An empty SQLite database file, made by `sqlite3` with `VACUUM`.
const EMPTY_DATABASE: &[u8] = include_bytes!("empty.sqlite");

/// What the page shows after a run.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Outcome {
    /// Rows per table, in catalog order.
    pub tables: Vec<(String, usize)>,
    pub masked: Vec<MaskedColumnReport>,
    pub certificate: Certificate,
    /// Public id of the key; the key itself is never returned.
    pub key_id: Option<String>,
    /// Whether a file was produced.
    pub written: bool,
    /// Why no file was produced.
    pub note: Option<String>,
    /// Rows per table in the source, for the share the slice keeps.
    pub source_rows: BTreeMap<String, u64>,
    /// The first rows of every table in the copy, with the source values of
    /// masked columns beside them.
    pub preview: Vec<Preview>,
}

/// A few rows of one table, as text (`None` is SQL NULL).
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Preview {
    pub table: String,
    pub columns: Vec<String>,
    /// Indexes of the masked columns.
    pub masked: Vec<usize>,
    pub rows: Vec<Vec<Option<String>>>,
    /// The same rows before masking, only for tables with masked columns.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub source: Vec<Vec<Option<String>>>,
}

const PREVIEW_ROWS: usize = 12;

fn texts(row: &[trueup_core::Value]) -> Vec<Option<String>> {
    row.iter().map(|v| if matches!(v, trueup_core::Value::Null) { None } else { Some(v.to_string()) }).collect()
}

/// Subsets, masks and certifies `source` (SQLite file bytes) as `config`
/// describes. Returns the outcome and, when the certificate passes (or
/// `ignore_certificate`), the masked copy as SQLite file bytes.
pub async fn copy(
    source: &[u8],
    source_name: &str,
    config: &str,
    key: &str,
    ignore_certificate: bool,
) -> Result<(Outcome, Option<Vec<u8>>), String> {
    let config = Config::parse(config).map_err(|e| error_chain(&e))?;
    let masked = config.masked_columns().map_err(|e| e.to_string())?;
    let masker = if masked.is_empty() { None } else { Some(Masker::new(key.as_bytes()).map_err(|e| e.to_string())?) };

    let mut source = Connection::sqlite_from_bytes(source, source_name).map_err(|e| e.to_string())?;
    let catalog = source.catalog(&[]).await.map_err(|e| e.to_string())?;
    let graph = Graph::build(&catalog, &config.references).map_err(|e| e.to_string())?;
    let mask_plan = plan_masks(&catalog, &graph, &masked).map_err(|e| e.to_string())?;

    source.begin_snapshot().await.map_err(|e| e.to_string())?;
    let (mut slices, _) = subset(&mut source, &catalog, &graph, &config).await.map_err(|e| e.to_string())?;
    let mut source_counts = BTreeMap::new();
    for spec in &config.certificate.distribution {
        let Some((table, column)) = split_column(spec) else { continue };
        let Some(t) = catalog.tables.iter().position(|x| Some(x) == catalog.find(&table)) else { continue };
        let Some(c) = catalog.tables[t].column_index(&column) else { continue };
        let counts = source.value_counts(&catalog.tables[t], &column, 100).await.map_err(|e| e.to_string())?;
        source_counts.insert((t, c), counts);
    }
    let mut source_rows = BTreeMap::new();
    for slice in &slices {
        let table = &catalog.tables[slice.table];
        if let Ok(n) = source.count(table, &[], &trueup_connect::KeyRange::all()).await {
            source_rows.insert(table.name.to_string(), n);
        }
    }
    source.end_snapshot().await.map_err(|e| e.to_string())?;
    let before: Vec<Vec<Vec<trueup_core::Value>>> =
        slices.iter().map(|s| s.rows.iter().take(PREVIEW_ROWS).cloned().collect()).collect();

    let (masked_report, observed) = match &masker {
        Some(m) => mask_slices(&catalog, &mask_plan, m, &mut slices).map_err(|e| e.to_string())?,
        None => (Vec::new(), MaskObservations::default()),
    };
    let certificate = certify(&Inputs {
        catalog: &catalog,
        graph: &graph,
        slices: &slices,
        masks: &mask_plan,
        observed: &observed,
        masker: masker.as_ref(),
        thresholds: &config.certificate,
        source_counts: &source_counts,
    });
    let preview = slices
        .iter()
        .zip(&before)
        .map(|(slice, before)| {
            let table = &catalog.tables[slice.table];
            let masked: Vec<usize> =
                mask_plan.rules.keys().filter(|(t, _)| *t == slice.table).map(|(_, c)| *c).collect();
            Preview {
                table: table.name.to_string(),
                columns: table.columns.iter().map(|c| c.name.clone()).collect(),
                rows: slice.rows.iter().take(PREVIEW_ROWS).map(|r| texts(r)).collect(),
                source: if masked.is_empty() { Vec::new() } else { before.iter().map(|r| texts(r)).collect() },
                masked,
            }
        })
        .collect();
    let mut outcome = Outcome {
        source_rows,
        preview,
        tables: slices.iter().map(|s| (catalog.tables[s.table].name.to_string(), s.rows.len())).collect(),
        masked: masked_report,
        key_id: masker.as_ref().map(Masker::key_id),
        written: false,
        note: None,
        certificate,
    };
    if !outcome.certificate.passed && !ignore_certificate {
        outcome.note = Some("the certificate failed, so no copy was made".into());
        return Ok((outcome, None));
    }

    // A fresh, empty database file (one page, no tables): the browser has no
    // file system to create one on, and SQLite cannot grow a zero-length
    // in-memory image.
    let mut target = Connection::sqlite_from_bytes(EMPTY_DATABASE, "masked copy").map_err(|e| e.to_string())?;
    let all: Vec<usize> = (0..catalog.tables.len()).collect();
    let empty = trueup_core::Catalog::default();
    let ddl = render_ddl(&plan_tables(&catalog, &all, &empty, Dialect::Sqlite, Dialect::Sqlite), Dialect::Sqlite);
    target.execute(&ddl, &[]).await.map_err(|e| e.to_string())?;
    let target_catalog = target.catalog(&[]).await.map_err(|e| e.to_string())?;
    let plan = to_plan(
        &catalog,
        &slices,
        &target_catalog,
        Endpoint { engine: "sqlite".into(), display: source_name.into() },
        Endpoint { engine: "sqlite".into(), display: "masked copy".into() },
        String::new(),
    )
    .map_err(|e| e.to_string())?;
    target.execute_plan(&plan).await.map_err(|e| e.to_string())?;
    let bytes = target.sqlite_bytes().map_err(|e| e.to_string())?;
    outcome.written = true;
    Ok((outcome, Some(bytes)))
}

fn error_chain(e: &dyn std::error::Error) -> String {
    let mut text = e.to_string();
    let mut cause = e.source();
    while let Some(c) = cause {
        text.push_str(": ");
        text.push_str(&c.to_string());
        cause = c.source();
    }
    text
}

#[cfg(target_family = "wasm")]
mod web {
    use wasm_bindgen::prelude::*;

    /// `copy(sourceBytes, sourceName, configToml, key, ignoreCertificate)`
    /// resolves to `{ outcome: string (JSON), file: Uint8Array | null }`.
    #[wasm_bindgen]
    pub fn copy(
        source: Vec<u8>,
        source_name: String,
        config: String,
        key: String,
        ignore_certificate: bool,
    ) -> js_sys::Promise {
        wasm_bindgen_futures::future_to_promise(async move {
            let (outcome, file) = super::copy(&source, &source_name, &config, &key, ignore_certificate)
                .await
                .map_err(|e| JsValue::from_str(&e))?;
            let json = serde_json::to_string(&outcome).map_err(|e| JsValue::from_str(&e.to_string()))?;
            let result = js_sys::Object::new();
            js_sys::Reflect::set(&result, &"outcome".into(), &JsValue::from_str(&json))?;
            let file = match file {
                Some(bytes) => js_sys::Uint8Array::from(bytes.as_slice()).into(),
                None => JsValue::NULL,
            };
            js_sys::Reflect::set(&result, &"file".into(), &file)?;
            Ok(result.into())
        })
    }

    #[wasm_bindgen]
    pub fn version() -> String {
        env!("CARGO_PKG_VERSION").to_owned()
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn source_file() -> Vec<u8> {
        static RUN: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = RUN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("stunt-wasm-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("source.db");
        let _ = std::fs::remove_file(&path);
        let db = rusqlite::Connection::open(&path).unwrap();
        db.execute_batch(
            "CREATE TABLE customer (id INTEGER PRIMARY KEY, email TEXT NOT NULL, country TEXT NOT NULL);
             CREATE TABLE orders (id INTEGER PRIMARY KEY, customer_id INTEGER NOT NULL REFERENCES customer(id));",
        )
        .unwrap();
        for i in 1..=30 {
            db.execute(
                "INSERT INTO customer VALUES (?1, ?2, ?3)",
                rusqlite::params![i, format!("user{i}@example.test"), if i % 3 == 0 { "TR" } else { "DE" }],
            )
            .unwrap();
            db.execute("INSERT INTO orders VALUES (?1, ?1)", [i]).unwrap();
        }
        drop(db);
        std::fs::read(&path).unwrap()
    }

    const CONFIG: &str = r#"
[[root]]
table = "customer"
where = "country = 'TR'"

[mask.columns]
"customer.email" = "email"
"#;

    #[tokio::test]
    async fn a_dropped_file_comes_back_masked_and_certified() {
        let (outcome, file) = copy(&source_file(), "source.db", CONFIG, "browser test key 0001", false).await.unwrap();
        assert!(outcome.certificate.passed, "{:?}", outcome.certificate);
        assert!(outcome.written);
        let rows =
            |name: &str| outcome.tables.iter().find(|(t, _)| t.rsplit('.').next() == Some(name)).map(|(_, n)| *n);
        assert_eq!(rows("customer"), Some(10));
        assert_eq!(rows("orders"), Some(10));
        let path = std::env::temp_dir().join(format!("stunt-wasm-out-{}.db", std::process::id()));
        std::fs::write(&path, file.unwrap()).unwrap();
        let db = rusqlite::Connection::open(&path).unwrap();
        let n: i64 =
            db.query_row("SELECT count(*) FROM customer WHERE email LIKE '%example.test'", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 0);
        let n: i64 = db.query_row("SELECT count(*) FROM orders", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 10);
        let json = serde_json::to_string(&outcome).unwrap();
        assert!(!json.contains("browser test key"), "the key never comes back");
    }

    #[tokio::test]
    async fn a_failing_certificate_returns_no_file() {
        let leaky = CONFIG.replace("[mask.columns]\n\"customer.email\" = \"email\"\n", "");
        let (outcome, file) = copy(&source_file(), "source.db", &leaky, "", false).await.unwrap();
        assert!(!outcome.certificate.passed);
        assert!(file.is_none() && !outcome.written);
        assert!(outcome.note.unwrap().contains("certificate"));
    }

    #[tokio::test]
    async fn bad_input_is_explained() {
        let err = copy(b"not a database", "x.db", CONFIG, "browser test key 0001", false).await.unwrap_err();
        assert!(!err.is_empty());
        let err = copy(&source_file(), "source.db", "[[root]]\nwher = 1", "k", false).await.unwrap_err();
        assert!(err.contains("wher"), "{err}");
    }
}
