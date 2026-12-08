//! PostgreSQL end to end; runs when `STUNT_PG_URL` names a server where the
//! user may create databases (CI starts one).

#![allow(clippy::unwrap_used)]

use std::process::Command;

use tokio_postgres::NoTls;

const SCHEMA: &str = "
CREATE TABLE department (
    id int PRIMARY KEY,
    name text NOT NULL,
    head_id int
);
CREATE TABLE employee (
    id int GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    department_id int NOT NULL REFERENCES department(id) DEFERRABLE INITIALLY DEFERRED,
    email text NOT NULL UNIQUE,
    hired timestamptz NOT NULL,
    salary numeric(10,2),
    badge uuid NOT NULL,
    profile jsonb
);
ALTER TABLE department ADD FOREIGN KEY (head_id) REFERENCES employee(id) DEFERRABLE INITIALLY DEFERRED;
CREATE TABLE project (
    code text,
    year int,
    lead_id int REFERENCES employee(id),
    PRIMARY KEY (code, year)
);
CREATE TABLE assignment (
    employee_id int REFERENCES employee(id),
    code text,
    year int,
    FOREIGN KEY (code, year) REFERENCES project(code, year),
    PRIMARY KEY (employee_id, code, year)
);
";

const DATA: &str = "
BEGIN;
INSERT INTO department VALUES (1, 'Platform', NULL), (2, 'Data', NULL), (3, 'Sales', NULL);
INSERT INTO employee (department_id, email, hired, salary, badge, profile)
SELECT 1 + (i % 3), 'emp' || i || '@corp.test', timestamptz '2020-01-01 09:00+03' + i * interval '1 day',
       1000 + i, md5(i::text)::uuid, jsonb_build_object('level', i % 5)
FROM generate_series(1, 90) AS i;
UPDATE department SET head_id = id;
INSERT INTO project SELECT 'P' || (i % 7), 2025 + (i % 2), i FROM generate_series(1, 14) AS i;
INSERT INTO assignment SELECT e, 'P' || (e % 7), 2025 + (e % 2) FROM generate_series(1, 90) AS e;
COMMIT;
";

fn with_db(url: &str, db: &str) -> String {
    let (base, _) = url.rsplit_once('/').unwrap();
    format!("{base}/{db}")
}

async fn client(url: &str) -> tokio_postgres::Client {
    let (c, conn) = tokio_postgres::connect(url, NoTls).await.unwrap();
    tokio::spawn(conn);
    c
}

#[tokio::test]
async fn postgres_to_postgres_keeps_cycles_identity_and_composite_keys() {
    let Ok(admin) = std::env::var("STUNT_PG_URL") else {
        eprintln!("skipped: STUNT_PG_URL not set");
        return;
    };
    let tag = std::process::id();
    let (src_db, dst_db) = (format!("stunt_src_{tag}"), format!("stunt_dst_{tag}"));
    let root = client(&admin).await;
    for db in [&src_db, &dst_db] {
        root.batch_execute(&format!("DROP DATABASE IF EXISTS {db}")).await.unwrap();
        root.batch_execute(&format!("CREATE DATABASE {db}")).await.unwrap();
    }
    let (src_url, dst_url) = (with_db(&admin, &src_db), with_db(&admin, &dst_db));
    let src = client(&src_url).await;
    src.batch_execute(SCHEMA).await.unwrap();
    src.batch_execute(DATA).await.unwrap();
    let dst = client(&dst_url).await;
    dst.batch_execute(SCHEMA).await.unwrap();

    let dir = tempfile::tempdir().unwrap();
    let cfg = dir.path().join("stunt.toml");
    std::fs::write(
        &cfg,
        r#"
schemas = ["public"]

[[root]]
table = "assignment"
where = "code ILIKE 'p3'"

[follow]
children = 0

[mask.columns]
"employee.email" = "email"
"#,
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_stunt"))
        .args(["run", "-c", cfg.to_str().unwrap(), "--source", &src_url, "--target", &dst_url])
        .env("STUNT_KEY", "postgres test key 123")
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));

    let one = |sql: &'static str| {
        let dst = &dst;
        async move { dst.query_one(sql, &[]).await.unwrap().get::<_, i64>(0) }
    };
    // Roots: employees 3, 10, 17, … (e % 7 = 3) — 13 of them.
    assert_eq!(one("SELECT count(*) FROM assignment").await, 13);
    // Their projects, each project's lead, every employee's department and
    // every department's head (a deferred cycle) arrived.
    assert_eq!(one("SELECT count(*) FROM project").await, 2);
    assert_eq!(one("SELECT count(*) FROM department").await, 3);
    assert_eq!(
        one(
            "SELECT count(*) FROM employee e WHERE NOT EXISTS (SELECT 1 FROM department d WHERE d.id = e.department_id)"
        )
        .await,
        0
    );
    assert_eq!(one("SELECT count(*) FROM employee WHERE email LIKE '%corp.test'").await, 0);
    // Identity values were kept (OVERRIDING SYSTEM VALUE), types survived.
    let kept = dst
        .query_one(
            "SELECT e.id::bigint, e.salary::text, e.badge::text, e.profile->>'level', to_char(e.hired AT TIME ZONE 'UTC', 'YYYY-MM-DD HH24:MI') FROM employee e WHERE e.id = 3",
            &[],
        )
        .await
        .unwrap();
    assert_eq!(kept.get::<_, i64>(0), 3);
    assert_eq!(kept.get::<_, String>(1), "1003.00");
    assert_eq!(kept.get::<_, String>(2), "eccbc87e-4b5c-e2fe-2830-8fd9f2a7baf3");
    assert_eq!(kept.get::<_, String>(3), "3");
    assert_eq!(kept.get::<_, String>(4), "2020-01-04 06:00");

    // Sequences moved past the copied keys: the application's next insert
    // gets a fresh id instead of colliding with a copied row.
    let max = one("SELECT max(id)::bigint FROM employee").await;
    let next: i32 = dst
        .query_one(
            "INSERT INTO employee (department_id, email, hired, badge) VALUES (1, 'new@example.com', now(), gen_random_uuid()) RETURNING id",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    assert!(i64::from(next) > max, "next id {next} must follow the copied {max}");

    drop((src, dst));
    for db in [&src_db, &dst_db] {
        root.batch_execute(&format!("DROP DATABASE IF EXISTS {db} WITH (FORCE)")).await.unwrap();
    }
}
