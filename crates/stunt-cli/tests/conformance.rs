//! Every source engine into every target engine.
//!
//! The same schema (a department/employee foreign-key cycle, a mentor self
//! reference, a composite key) and the same rows are loaded into each
//! available engine; then for every ordered pair a subset is copied and the
//! target is checked: exact row counts, no dangling reference, masked
//! e-mail addresses, Unicode and decimals intact.
//!
//! SQLite always runs. PostgreSQL, MySQL, MariaDB and SQL Server join when
//! STUNT_TEST_PG / STUNT_TEST_MYSQL / STUNT_TEST_MARIADB / STUNT_TEST_MSSQL
//! name a server (`postgres://user:pass@host:port`, no database).

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeSet;
use std::process::Command;

use mysql_async::prelude::Queryable;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Engine {
    Postgres,
    Mysql,
    Mariadb,
    SqlServer,
    Sqlite,
}

const ENGINES: [Engine; 5] = [Engine::Postgres, Engine::Mysql, Engine::Mariadb, Engine::SqlServer, Engine::Sqlite];
const EMPLOYEES: i64 = 60;

impl Engine {
    fn tag(self) -> &'static str {
        match self {
            Engine::Postgres => "pg",
            Engine::Mysql => "my",
            Engine::Mariadb => "ma",
            Engine::SqlServer => "ms",
            Engine::Sqlite => "lite",
        }
    }

    fn base(self) -> Option<String> {
        let key = match self {
            Engine::Postgres => "STUNT_TEST_PG",
            Engine::Mysql => "STUNT_TEST_MYSQL",
            Engine::Mariadb => "STUNT_TEST_MARIADB",
            Engine::SqlServer => "STUNT_TEST_MSSQL",
            Engine::Sqlite => return Some(String::new()),
        };
        std::env::var(key).ok().filter(|s| !s.is_empty())
    }

    fn ddl(self) -> String {
        let (text, ts, nchar, deferrable) = match self {
            Engine::Postgres => ("varchar", "timestamp", "varchar(200)", " DEFERRABLE INITIALLY DEFERRED"),
            Engine::Mysql | Engine::Mariadb => ("varchar", "datetime(6)", "varchar(200)", ""),
            Engine::SqlServer => ("nvarchar", "datetime2", "nvarchar(200)", ""),
            Engine::Sqlite => ("varchar", "text", "text", " DEFERRABLE INITIALLY DEFERRED"),
        };
        // Table-level constraints only: MySQL ignores inline REFERENCES.
        let head = if self == Engine::Sqlite {
            ", FOREIGN KEY (head_id) REFERENCES emp(id) DEFERRABLE INITIALLY DEFERRED"
        } else {
            ""
        };
        format!(
            "CREATE TABLE dept (id int PRIMARY KEY, name {text}(40) NOT NULL, head_id int{head});
             CREATE TABLE emp (
                id int PRIMARY KEY,
                dept_id int NOT NULL,
                mentor_id int,
                email {text}(80) NOT NULL,
                phone {text}(30),
                salary decimal(10,2),
                hired {ts},
                note {nchar},
                CONSTRAINT emp_dept FOREIGN KEY (dept_id) REFERENCES dept(id){deferrable},
                CONSTRAINT emp_mentor FOREIGN KEY (mentor_id) REFERENCES emp(id)
             );
             CREATE TABLE proj (
                code {text}(10),
                yr int,
                lead_id int,
                PRIMARY KEY (code, yr),
                FOREIGN KEY (lead_id) REFERENCES emp(id)
             );
             CREATE TABLE assign (
                emp_id int,
                code {text}(10),
                yr int,
                PRIMARY KEY (emp_id, code, yr),
                FOREIGN KEY (emp_id) REFERENCES emp(id),
                FOREIGN KEY (code, yr) REFERENCES proj(code, yr)
             );"
        )
    }

    /// SQLite declares the cycle's second edge inline; the others add it.
    fn ddl_after(self) -> Option<String> {
        let deferrable = if self == Engine::Postgres { " DEFERRABLE INITIALLY DEFERRED" } else { "" };
        (self != Engine::Sqlite).then(|| {
            format!("ALTER TABLE dept ADD CONSTRAINT dept_head FOREIGN KEY (head_id) REFERENCES emp(id){deferrable}")
        })
    }

    fn data(self) -> Vec<String> {
        let n = if self == Engine::SqlServer { "N" } else { "" };
        let mut out =
            vec!["INSERT INTO dept VALUES (1, 'Platform', NULL), (2, 'Data', NULL), (3, 'Satış', NULL)".to_owned()];
        let emps: Vec<String> = (1..=EMPLOYEES)
            .map(|i| {
                let mentor = if i > 3 { (i - 3).to_string() } else { "NULL".into() };
                format!(
                    "({i}, {}, {mentor}, 'emp{i}@corp.test', '+90 000 000 {i:04}', {}.25, '2024-01-{:02} 09:30:00', {n}'Ayşe çalıştı {i}')",
                    1 + i % 3,
                    1000 + i,
                    1 + i % 28
                )
            })
            .collect();
        out.push(format!("INSERT INTO emp VALUES {}", emps.join(", ")));
        let projs: Vec<String> = (1..=10).map(|i| format!("('P{}', {}, {i})", i % 5, 2025 + i % 2)).collect();
        out.push(format!("INSERT INTO proj VALUES {}", projs.join(", ")));
        let assigns: Vec<String> = (1..=EMPLOYEES).map(|e| format!("({e}, 'P{}', {})", e % 5, 2025 + e % 2)).collect();
        out.push(format!("INSERT INTO assign VALUES {}", assigns.join(", ")));
        out.push("UPDATE dept SET head_id = id".to_owned());
        out
    }
}

fn mysql_url(base: &str) -> String {
    format!("{}?prefer_socket=false", base.replacen("mariadb://", "mysql://", 1))
}

async fn mssql_client(
    base: &str,
    database: &str,
) -> tiberius::Client<tokio_util::compat::Compat<tokio::net::TcpStream>> {
    use tokio_util::compat::TokioAsyncWriteCompatExt;
    let rest = base.strip_prefix("sqlserver://").expect("sqlserver:// URL");
    let (user_pass, host_port) = rest.rsplit_once('@').expect("user@host");
    let (user, pass) = user_pass.split_once(':').expect("user:password");
    let (host, port) = host_port.split_once(':').unwrap_or((host_port, "1433"));
    let mut config = tiberius::Config::new();
    config.host(host);
    config.port(port.parse().expect("port"));
    config.database(database);
    config.authentication(tiberius::AuthMethod::sql_server(user, pass));
    config.encryption(tiberius::EncryptionLevel::NotSupported);
    let tcp = tokio::net::TcpStream::connect(config.get_addr()).await.expect("connect");
    tiberius::Client::connect(config, tcp.compat_write()).await.expect("login")
}

/// A fresh database holding the schema (and the rows, for a source);
/// returns its connection URL.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Fill {
    /// Schema and rows: a source.
    Rows,
    /// Schema only: a target made by hand.
    Schema,
    /// Nothing: a target for `--create-schema`.
    Empty,
}

async fn create(e: Engine, name: &str, dir: &std::path::Path, fill: Fill) -> String {
    let base = e.base().unwrap();
    let mut sql = Vec::new();
    if fill != Fill::Empty {
        sql.push(e.ddl());
        sql.extend(e.ddl_after());
    }
    if fill == Fill::Rows {
        sql.extend(e.data());
    }
    match e {
        Engine::Sqlite => {
            let path = dir.join(format!("{name}.db"));
            let c = rusqlite::Connection::open(&path).unwrap();
            c.execute_batch("PRAGMA user_version = 1").unwrap();
            for s in &sql {
                c.execute_batch(s).unwrap();
            }
            format!("sqlite:{}", path.display())
        }
        Engine::Postgres => {
            let (admin, conn) =
                tokio_postgres::connect(&format!("{base}/postgres"), tokio_postgres::NoTls).await.unwrap();
            tokio::spawn(conn);
            admin.batch_execute(&format!("DROP DATABASE IF EXISTS {name} WITH (FORCE)")).await.unwrap();
            admin.batch_execute(&format!("CREATE DATABASE {name}")).await.unwrap();
            let url = format!("{base}/{name}");
            let (c, conn) = tokio_postgres::connect(&url, tokio_postgres::NoTls).await.unwrap();
            tokio::spawn(conn);
            for s in &sql {
                c.batch_execute(s).await.unwrap();
            }
            url
        }
        Engine::Mysql | Engine::Mariadb => {
            let mut c = mysql_async::Conn::new(mysql_async::Opts::from_url(&mysql_url(&base)).unwrap()).await.unwrap();
            c.query_drop(format!("DROP DATABASE IF EXISTS {name}")).await.unwrap();
            c.query_drop(format!("CREATE DATABASE {name} CHARACTER SET utf8mb4")).await.unwrap();
            c.query_drop(format!("USE {name}")).await.unwrap();
            for s in &sql {
                c.query_drop(s).await.unwrap();
            }
            format!("{base}/{name}")
        }
        Engine::SqlServer => {
            let mut admin = mssql_client(&base, "master").await;
            admin
                .simple_query(format!(
                    "IF DB_ID('{name}') IS NOT NULL DROP DATABASE [{name}]; CREATE DATABASE [{name}]; \
                     ALTER DATABASE [{name}] SET ALLOW_SNAPSHOT_ISOLATION ON"
                ))
                .await
                .unwrap()
                .into_results()
                .await
                .unwrap();
            let mut c = mssql_client(&base, name).await;
            for s in &sql {
                c.simple_query(s.as_str()).await.unwrap().into_results().await.unwrap();
            }
            format!("{base}/{name}?encrypt=false")
        }
    }
}

/// One integer from a query on the target.
async fn scalar(e: Engine, url: &str, sql: &str) -> i64 {
    match e {
        Engine::Sqlite => {
            let c = rusqlite::Connection::open(url.strip_prefix("sqlite:").unwrap()).unwrap();
            c.query_row(sql, [], |r| r.get(0)).unwrap()
        }
        Engine::Postgres => {
            let (c, conn) = tokio_postgres::connect(url, tokio_postgres::NoTls).await.unwrap();
            tokio::spawn(conn);
            c.query_one(&format!("SELECT ({sql})::bigint"), &[]).await.unwrap().get(0)
        }
        Engine::Mysql | Engine::Mariadb => {
            let (base, db) = url.rsplit_once('/').unwrap();
            let mut c = mysql_async::Conn::new(mysql_async::Opts::from_url(&mysql_url(base)).unwrap()).await.unwrap();
            c.query_drop(format!("USE {db}")).await.unwrap();
            c.query_first::<i64, _>(sql).await.unwrap().unwrap()
        }
        Engine::SqlServer => {
            let (base, db) = url.trim_end_matches("?encrypt=false").rsplit_once('/').unwrap();
            let mut c = mssql_client(base, db).await;
            let row = c
                .simple_query(format!("SELECT CAST(({sql}) AS bigint)"))
                .await
                .unwrap()
                .into_row()
                .await
                .unwrap()
                .unwrap();
            row.get::<i64, _>(0).unwrap()
        }
    }
}

/// Employees the subset must hold: assignment roots, project leads,
/// department heads, and every mentor above them.
fn expected_employees() -> usize {
    let mut set: BTreeSet<i64> = (1..=EMPLOYEES).filter(|e| e % 5 == 2).collect();
    set.extend([2, 7, 1, 2, 3]);
    loop {
        let more: Vec<i64> = set.iter().filter(|&&e| e > 3).map(|e| e - 3).filter(|m| !set.contains(m)).collect();
        if more.is_empty() {
            return set.len();
        }
        set.extend(more);
    }
}

#[tokio::test]
async fn every_engine_pair() {
    let dir = tempfile::tempdir().unwrap();
    let pid = std::process::id();
    let engines: Vec<Engine> = ENGINES.into_iter().filter(|e| e.base().is_some()).collect();
    eprintln!("engines: {engines:?}");
    let cfg = dir.path().join("stunt.toml");
    std::fs::write(
        &cfg,
        r#"
[[root]]
table = "assign"
where = "code = 'P2'"
# All twelve match; the limit still runs as SQL on every engine, over a
# composite key.
limit = 12

[[root]]
table = "proj"
where = "code = 'P2'"
limit = 1

[follow]
children = 0

[mask.columns]
"emp.email" = "email"
"emp.phone" = "digits"
"#,
    )
    .unwrap();
    let want_emps = expected_employees() as i64;

    for &src in &engines {
        let source = create(src, &format!("stunt_c{pid}_{}", src.tag()), dir.path(), Fill::Rows).await;
        for (&dst, created) in engines.iter().flat_map(|d| [(d, false), (d, true)]) {
            let pair = format!("{} -> {}{}", src.tag(), dst.tag(), if created { " (created)" } else { "" });
            let name = format!("stunt_c{pid}_{}_{}{}", src.tag(), dst.tag(), if created { "_new" } else { "" });
            let target = create(dst, &name, dir.path(), if created { Fill::Empty } else { Fill::Schema }).await;
            let mut args = vec!["run", "-c", cfg.to_str().unwrap(), "--source", &source, "--target", &target];
            if created {
                args.push("--create-schema");
            }
            let out = Command::new(env!("CARGO_BIN_EXE_stunt"))
                .args(&args)
                .env("STUNT_KEY", "conformance key 0001")
                .output()
                .unwrap();
            assert!(out.status.success(), "{pair}: {}", String::from_utf8_lossy(&out.stderr));
            let q = |sql: &'static str| scalar(dst, &target, sql);
            assert_eq!(q("SELECT count(*) FROM assign").await, 12, "{pair}");
            assert_eq!(q("SELECT count(*) FROM proj").await, 2, "{pair}");
            assert_eq!(q("SELECT count(*) FROM dept").await, 3, "{pair}");
            assert_eq!(q("SELECT count(*) FROM emp").await, want_emps, "{pair}");
            assert_eq!(
                q("SELECT count(*) FROM emp e WHERE e.mentor_id IS NOT NULL AND NOT EXISTS (SELECT 1 FROM emp m WHERE m.id = e.mentor_id)").await,
                0,
                "{pair}"
            );
            assert_eq!(
                q("SELECT count(*) FROM dept d WHERE NOT EXISTS (SELECT 1 FROM emp e WHERE e.id = d.head_id)").await,
                0,
                "{pair}"
            );
            assert_eq!(q("SELECT count(*) FROM emp WHERE email LIKE '%corp.test'").await, 0, "{pair}");
            assert_eq!(q("SELECT count(*) FROM emp WHERE email LIKE '%@example.com'").await, want_emps, "{pair}");
            let unicode = if dst == Engine::SqlServer {
                "SELECT count(*) FROM emp WHERE note LIKE N'%çalıştı%'"
            } else {
                "SELECT count(*) FROM emp WHERE note LIKE '%çalıştı%'"
            };
            assert_eq!(q(unicode).await, want_emps, "{pair}");
            assert_eq!(
                q("SELECT count(*) FROM emp WHERE salary * 100 = 1000 * 100 + id * 100 + 25").await,
                want_emps,
                "{pair}"
            );
            assert_eq!(q("SELECT count(*) FROM emp WHERE id = 2 AND hired = '2024-01-03 09:30:00'").await, 1, "{pair}");
            // Nothing moved: a refresh across engines must find nothing to do.
            let mut again = args.clone();
            again.retain(|a| *a != "--create-schema");
            again.push("--refresh");
            let out = Command::new(env!("CARGO_BIN_EXE_stunt"))
                .args(&again)
                .env("STUNT_KEY", "conformance key 0001")
                .output()
                .unwrap();
            let stderr = String::from_utf8_lossy(&out.stderr);
            assert!(out.status.success(), "{pair} refresh: {stderr}");
            assert!(stderr.contains("refresh: 0 insert(s), 0 update(s), 0 delete(s)"), "{pair} refresh: {stderr}");
            eprintln!("{pair}: ok");
        }
    }
}
