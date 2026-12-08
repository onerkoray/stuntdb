//! End to end on SQLite: subset, mask, write, then check the copy.

#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};
use std::process::Command;

use rusqlite::Connection;

const SCHEMA: &str = "
CREATE TABLE country (code TEXT PRIMARY KEY, name TEXT NOT NULL);
CREATE TABLE customer (
    id INTEGER PRIMARY KEY,
    email TEXT UNIQUE,
    full_name TEXT,
    phone TEXT,
    country TEXT REFERENCES country(code),
    referred_by INTEGER REFERENCES customer(id)
);
CREATE TABLE product (id INTEGER PRIMARY KEY, name TEXT NOT NULL);
CREATE TABLE orders (id INTEGER PRIMARY KEY, customer_id INTEGER NOT NULL REFERENCES customer(id), placed TEXT);
CREATE TABLE order_item (
    order_id INTEGER REFERENCES orders(id),
    product_id INTEGER REFERENCES product(id),
    qty INTEGER NOT NULL,
    PRIMARY KEY (order_id, product_id)
);
CREATE TABLE audit_log (id INTEGER PRIMARY KEY, customer_id INTEGER REFERENCES customer(id), note TEXT);
CREATE TABLE payment (id INTEGER PRIMARY KEY, customer_ref INTEGER, card TEXT);
";

fn seed(path: &Path) {
    let c = Connection::open(path).unwrap();
    c.execute_batch(SCHEMA).unwrap();
    c.execute_batch("INSERT INTO country VALUES ('TR', 'Türkiye'), ('DE', 'Germany'), ('US', 'United States');")
        .unwrap();
    for p in 1..=50i64 {
        c.execute("INSERT INTO product VALUES (?1, ?2)", rusqlite::params![p, format!("Product {p}")]).unwrap();
    }
    let countries = ["TR", "DE", "US"];
    for i in 1..=200i64 {
        let referred = (i > 3).then_some(i - 3);
        c.execute(
            "INSERT INTO customer VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            rusqlite::params![
                i,
                format!("person{i}@real-mail.test"),
                format!("Real Person {i}"),
                format!("+90 532 555 {:04}", i),
                countries[(i % 3) as usize],
                referred
            ],
        )
        .unwrap();
        for k in 0..2 {
            let order = i * 10 + k;
            c.execute("INSERT INTO orders VALUES (?1, ?2, '2026-11-01')", rusqlite::params![order, i]).unwrap();
            for p in 0..2 {
                let product = (i + k + p) % 50 + 1;
                c.execute("INSERT OR IGNORE INTO order_item VALUES (?1, ?2, 1)", rusqlite::params![order, product])
                    .unwrap();
            }
        }
        c.execute("INSERT INTO audit_log VALUES (?1, ?1, 'login')", [i]).unwrap();
        c.execute("INSERT INTO payment VALUES (?1, ?1, '4111 1111 1111 1111')", [i]).unwrap();
    }
}

fn empty_target(path: &Path) {
    Connection::open(path).unwrap().execute_batch(SCHEMA).unwrap();
}

fn config(dir: &Path, source: &Path) -> PathBuf {
    let path = dir.join("stunt.toml");
    std::fs::write(
        &path,
        format!(
            r#"
source = "sqlite:{}"

[[root]]
table = "customer"
where = "country = 'TR'"
limit = 10

[follow]
children = 2
skip = ["audit_log"]

[[reference]]
table = "payment"
columns = ["customer_ref"]
ref_table = "customer"
ref_columns = ["id"]

[mask.columns]
"customer.email" = "email"
"customer.full_name" = "full_name"
"customer.phone" = "digits"
"payment.card" = "luhn"
"#,
            source.display()
        ),
    )
    .unwrap();
    path
}

fn stunt(args: &[&str], key: &str) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_stunt")).args(args).env("STUNT_KEY", key).output().unwrap()
}

fn dump(path: &Path) -> Vec<String> {
    let c = Connection::open(path).unwrap();
    let mut out = Vec::new();
    for table in ["country", "customer", "product", "orders", "order_item", "audit_log", "payment"] {
        let mut stmt = c.prepare(&format!("SELECT * FROM {table} ORDER BY 1, 2")).unwrap();
        let n = stmt.column_count();
        let rows = stmt
            .query_map([], |r| {
                let cells: Vec<String> = (0..n).map(|i| format!("{:?}", r.get_ref(i).unwrap())).collect::<Vec<_>>();
                Ok(format!("{table}|{}", cells.join("|")))
            })
            .unwrap();
        out.extend(rows.map(Result::unwrap));
    }
    out
}

fn count(c: &Connection, sql: &str) -> i64 {
    c.query_row(sql, [], |r| r.get(0)).unwrap()
}

#[test]
fn subset_is_complete_masked_and_repeatable() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source.db");
    seed(&source);
    let cfg = config(dir.path(), &source);
    let key = "test key, long enough";

    let mut targets = Vec::new();
    for name in ["a.db", "b.db"] {
        let target = dir.path().join(name);
        empty_target(&target);
        let report = dir.path().join(format!("{name}.json"));
        let out = stunt(
            &[
                "run",
                "-c",
                cfg.to_str().unwrap(),
                "--target",
                &format!("sqlite:{}", target.display()),
                "--report",
                report.to_str().unwrap(),
            ],
            key,
        );
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        targets.push((target, report));
    }

    let (a, report) = &targets[0];
    let c = Connection::open(a).unwrap();
    // Nothing points nowhere, declared or configured.
    assert_eq!(count(&c, "SELECT count(*) FROM pragma_foreign_key_check"), 0);
    assert_eq!(count(&c, "SELECT count(*) FROM payment WHERE customer_ref NOT IN (SELECT id FROM customer)"), 0);
    // The ten roots, with their orders and the orders' items.
    assert_eq!(count(&c, "SELECT count(*) FROM customer WHERE id IN (3,6,9,12,15,18,21,24,27,30)"), 10);
    assert_eq!(count(&c, "SELECT count(*) FROM orders WHERE customer_id IN (3,6,9,12,15,18,21,24,27,30)"), 20);
    assert_eq!(
        count(&c, "SELECT count(*) FROM order_item WHERE order_id IN (SELECT id FROM orders WHERE customer_id <= 30)"),
        40
    );
    // Children stop where asked; skipped tables stay empty.
    assert_eq!(count(&c, "SELECT count(*) FROM audit_log"), 0);
    assert_eq!(count(&c, "SELECT count(*) FROM customer"), 12, "roots, 33 (referred by root 30) and 36 (by 33)");
    assert_eq!(count(&c, "SELECT count(*) FROM country"), 1);
    // Masked: no original value survives, formats hold.
    assert_eq!(count(&c, "SELECT count(*) FROM customer WHERE email LIKE '%real-mail%' OR full_name LIKE 'Real%'"), 0);
    assert_eq!(count(&c, "SELECT count(*) FROM customer WHERE email NOT LIKE '%@example.com'"), 0);
    assert_eq!(
        count(
            &c,
            "SELECT count(*) FROM customer WHERE phone NOT GLOB '+[1-9][0-9] [0-9][0-9][0-9] [0-9][0-9][0-9] [0-9][0-9][0-9][0-9]'"
        ),
        0
    );
    assert_eq!(count(&c, "SELECT count(*) FROM payment WHERE card = '4111 1111 1111 1111'"), 0);
    // Same key, same copy.
    assert_eq!(dump(a), dump(&targets[1].0));

    let json: serde_json::Value = serde_json::from_slice(&std::fs::read(report).unwrap()).unwrap();
    assert_eq!(json["format"], "stunt.report/1");
    assert_eq!(json["key_id"].as_str().unwrap().len(), 12);
    assert!(!std::fs::read_to_string(report).unwrap().contains(key));
    assert_eq!(json["masked"].as_array().unwrap().len(), 4);
}

#[test]
fn a_full_target_is_refused_and_dry_run_touches_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source.db");
    seed(&source);
    let cfg = config(dir.path(), &source);
    let target = format!("sqlite:{}", source.display());
    let out = stunt(&["run", "-c", cfg.to_str().unwrap(), "--target", &target], "test key, long enough");
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("already holds"));

    let dry = stunt(&["run", "-c", cfg.to_str().unwrap(), "--dry-run"], "test key, long enough");
    assert!(dry.status.success(), "{}", String::from_utf8_lossy(&dry.stderr));
    assert!(String::from_utf8_lossy(&dry.stderr).contains("rows in"));

    let no_key = Command::new(env!("CARGO_BIN_EXE_stunt"))
        .args(["run", "-c", cfg.to_str().unwrap(), "--dry-run"])
        .env_remove("STUNT_KEY")
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&no_key.stderr).contains("$STUNT_KEY"));
}

#[test]
fn masking_a_key_carries_to_every_reference() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source.db");
    seed(&source);
    let cfg = config(dir.path(), &source);
    let text = std::fs::read_to_string(&cfg).unwrap() + "\"customer.id\" = \"hash\"\n";
    std::fs::write(&cfg, text).unwrap();
    let target = dir.path().join("t.db");
    empty_target(&target);
    let report = dir.path().join("r.json");
    let out = stunt(
        &[
            "run",
            "-c",
            cfg.to_str().unwrap(),
            "--target",
            &format!("sqlite:{}", target.display()),
            "--report",
            report.to_str().unwrap(),
        ],
        "test key, long enough",
    );
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let c = Connection::open(&target).unwrap();
    assert_eq!(count(&c, "SELECT count(*) FROM pragma_foreign_key_check"), 0);
    assert_eq!(count(&c, "SELECT count(*) FROM customer WHERE id <= 200"), 0);
    assert_eq!(count(&c, "SELECT count(*) FROM payment WHERE customer_ref NOT IN (SELECT id FROM customer)"), 0);
    assert_eq!(count(&c, "SELECT count(*) FROM orders"), 22);
    let json: serde_json::Value = serde_json::from_slice(&std::fs::read(&report).unwrap()).unwrap();
    let carried: Vec<&str> =
        json["masked"].as_array().unwrap().iter().filter_map(|m| m["carried_from"].as_str()).collect();
    assert_eq!(carried.len(), 4, "orders, referred_by, audit_log and the virtual payment reference: {carried:?}");
}
