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
                format!("+90 000 000 {:04}", i),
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
source = 'sqlite:{}'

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

fn run_with(cfg: &Path, target: &Path, extra: &[&str]) -> std::process::Output {
    let target = format!("sqlite:{}", target.display());
    let mut args = vec!["run", "-c", cfg.to_str().unwrap(), "--target", &target];
    args.extend_from_slice(extra);
    stunt(&args, "test key, long enough")
}

fn certificate(path: &Path) -> serde_json::Value {
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

fn check<'a>(cert: &'a serde_json::Value, name: &str) -> &'a serde_json::Value {
    cert["checks"].as_array().unwrap().iter().find(|c| c["name"] == name).unwrap()
}

#[test]
fn the_certificate_blocks_unmasked_and_leaked_personal_data() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source.db");
    seed(&source);
    // Free-text notes quoting an e-mail address, a phone number written
    // differently, and a card number: every one must be caught.
    Connection::open(&source)
        .unwrap()
        .execute_batch(
            "UPDATE audit_log SET note = 'reset link sent to person3@real-mail.test' WHERE id = 3;
             UPDATE audit_log SET note = 'called back on +90 (000) 000-00-06, no answer' WHERE id = 6;
             UPDATE audit_log SET note = 'refund to card 4111-1111-1111-1111 approved' WHERE id = 9;",
        )
        .unwrap();
    let cfg = config(dir.path(), &source);
    let base = std::fs::read_to_string(&cfg).unwrap();

    // 1. The notes travel with their customers: leaks. The name column is
    //    left unmasked: unmasked personal data.
    let leaky =
        base.replace("skip = [\"audit_log\"]", "skip = []").replace("\"customer.full_name\" = \"full_name\"\n", "");
    std::fs::write(&cfg, &leaky).unwrap();
    let target = dir.path().join("t.db");
    empty_target(&target);
    let cert = dir.path().join("cert.json");
    let out = run_with(&cfg, &target, &["--certificate", cert.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(3), "{}", String::from_utf8_lossy(&out.stderr));
    let c = certificate(&cert);
    assert_eq!(c["passed"], false);
    assert_eq!(check(&c, "leak_scan")["status"], "fail");
    assert_eq!(check(&c, "leak_scan")["findings"][0]["column"], "note");
    assert_eq!(check(&c, "leak_scan")["findings"][0]["count"], 3, "all three planted values");
    assert_eq!(check(&c, "unmasked_pii")["status"], "fail");
    assert_eq!(check(&c, "unmasked_pii")["findings"][0]["column"], "full_name");
    assert!(!std::fs::read_to_string(&cert).unwrap().contains("real-mail"), "no source value in the certificate");
    let t = Connection::open(&target).unwrap();
    assert_eq!(count(&t, "SELECT count(*) FROM customer"), 0, "nothing written");

    // 1b. Declaring the notes public silences the leak scan for that column
    //     only, and the certificate names the exemption.
    std::fs::write(&cfg, format!("{leaky}\n[certificate]\npublic = [\"audit_log.note\"]\n")).unwrap();
    let out = run_with(&cfg, &target, &["--certificate", cert.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(3), "the unmasked name still fails");
    let c = certificate(&cert);
    assert_eq!(check(&c, "leak_scan")["status"], "pass");
    assert!(check(&c, "leak_scan")["summary"].as_str().unwrap().ends_with("public, not scanned: audit_log.note"));

    // 2. Masking the note and accepting the name column as a warning passes;
    //    k-anonymity and drift are measured.
    let fixed = leaky.replace("[mask.columns]\n", "[mask.columns]\n\"audit_log.note\" = \"null\"\n")
        + "\n[certificate]\nunmasked_pii = \"warn\"\nk = 5\nquasi_identifiers = [\"customer.country\"]\ndistribution = [\"orders.placed\"]\n";
    std::fs::write(&cfg, &fixed).unwrap();
    let out = run_with(&cfg, &target, &["--certificate", cert.to_str().unwrap()]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let c = certificate(&cert);
    assert_eq!(c["passed"], true);
    assert_eq!(c["classification"], "pseudonymised", "keyed masks never make a copy anonymous");
    assert_eq!(check(&c, "unmasked_pii")["status"], "warn");
    assert_eq!(check(&c, "k_anonymity")["status"], "pass");
    assert_eq!(check(&c, "distribution")["status"], "pass");
    for name in ["referential_integrity", "leak_scan", "format_validity", "consistency"] {
        assert_eq!(check(&c, name)["status"], "pass", "{name}");
    }

    // 3. A k nobody can meet fails, and --ignore-certificate writes anyway.
    std::fs::write(&cfg, fixed.replace("k = 5", "k = 50")).unwrap();
    let again = dir.path().join("u.db");
    empty_target(&again);
    let out = run_with(&cfg, &again, &["--certificate", cert.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(3));
    assert_eq!(check(&certificate(&cert), "k_anonymity")["status"], "fail");
    let out = run_with(&cfg, &again, &["--ignore-certificate"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
}

#[test]
fn refresh_brings_a_copy_up_to_date_with_only_the_difference() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source.db");
    seed(&source);
    let cfg = config(dir.path(), &source);
    let copy = dir.path().join("copy.db");
    empty_target(&copy);
    let out = run_with(&cfg, &copy, &[]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));

    // The source moves on: an address changes, an order is cancelled,
    // another is placed.
    Connection::open(&source)
        .unwrap()
        .execute_batch(
            "UPDATE customer SET email = 'renamed3@real-mail.test' WHERE id = 3;
             DELETE FROM order_item WHERE order_id = 60;
             DELETE FROM orders WHERE id = 60;
             INSERT INTO orders VALUES (3002, 9, '2026-12-01');
             INSERT INTO order_item VALUES (3002, 7, 2);",
        )
        .unwrap();

    let report = dir.path().join("refresh.json");
    let out = run_with(&cfg, &copy, &["--refresh", "--report", report.to_str().unwrap()]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stderr}");
    let json: serde_json::Value = serde_json::from_slice(&std::fs::read(&report).unwrap()).unwrap();
    assert_eq!(json["refresh"]["inserts"], 2, "{stderr}");
    assert_eq!(json["refresh"]["updates"], 1, "{stderr}");
    assert_eq!(json["refresh"]["deletes"], 3, "the order and its two items: {stderr}");
    assert_eq!(json["written"], 6);

    // The refreshed copy is exactly what a fresh copy would be.
    let fresh = dir.path().join("fresh.db");
    empty_target(&fresh);
    assert!(run_with(&cfg, &fresh, &[]).status.success());
    assert_eq!(dump(&copy), dump(&fresh));

    // And a second refresh has nothing to do.
    let again = run_with(&cfg, &copy, &["--refresh"]);
    assert!(String::from_utf8_lossy(&again.stderr).contains("refresh: 0 insert(s), 0 update(s), 0 delete(s)"));
}

#[test]
fn colliding_masks_on_a_unique_column_are_refused_before_writing() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source.db");
    seed(&source);
    let cfg = config(dir.path(), &source);
    // Every e-mail masks to the same text: the target's UNIQUE would fail
    // halfway through the write; the certificate stops it first.
    let text = std::fs::read_to_string(&cfg)
        .unwrap()
        .replace("\"customer.email\" = \"email\"", "\"customer.email\" = \"const:same@example.com\"");
    std::fs::write(&cfg, text).unwrap();
    let target = dir.path().join("t.db");
    empty_target(&target);
    let cert = dir.path().join("cert.json");
    let out = run_with(&cfg, &target, &["--certificate", cert.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(3), "{}", String::from_utf8_lossy(&out.stderr));
    let c = certificate(&cert);
    assert_eq!(check(&c, "uniqueness")["status"], "fail");
    assert_eq!(check(&c, "uniqueness")["findings"][0]["column"], "email");
    assert_eq!(count(&Connection::open(&target).unwrap(), "SELECT count(*) FROM customer"), 0);
}
