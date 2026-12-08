//! Creating the target schema from the source catalog (`--create-schema`).
//!
//! PostgreSQL to PostgreSQL and SQLite to SQLite: column types are copied
//! as the source spells them. Otherwise each column's logical type is mapped
//! to the target's nearest type, keeping lengths, precision and scale where
//! the source catalog records them (every engine does since trueup records
//! declared types for MySQL and SQL Server). Primary keys, unique constraints and foreign keys are recreated;
//! defaults, checks, triggers, indexes and identity properties are not (a
//! test copy needs the data's shape, not the production schema's every
//! detail). Generated columns are left out: their values would be derived
//! from unmasked inputs.

use trueup_core::{Catalog, Column, LogicalType, Table, TableName};
use trueup_sql::Dialect;

/// The numbers in a type's parentheses: `varchar(40)` → `[40]`,
/// `numeric(10,2)` → `[10, 2]`.
fn params(type_name: &str) -> Vec<u32> {
    let Some(open) = type_name.find('(') else { return Vec::new() };
    let Some(close) = type_name[open..].find(')') else { return Vec::new() };
    type_name[open + 1..open + close].split(',').filter_map(|p| p.trim().parse().ok()).collect()
}

/// Whether a column is part of a key, where MySQL and SQL Server need a
/// bounded type.
fn keyed(table: &Table, column: &str) -> bool {
    table.primary_key.iter().any(|c| c == column)
        || table.unique.iter().flatten().any(|c| c == column)
        || table.foreign_keys.iter().flat_map(|f| &f.columns).any(|c| c == column)
}

fn int_type(type_name: &str, target: Dialect) -> String {
    let t = type_name.to_ascii_lowercase();
    let size = if t.contains("big") || t.contains("int8") {
        "bigint"
    } else if t.contains("small") || t.contains("tiny") || t.contains("int2") {
        "smallint"
    } else {
        "int"
    };
    match target {
        Dialect::Sqlite => "integer".into(),
        _ => size.into(),
    }
}

/// The target type for a column of another engine.
pub fn map_type(column: &Column, keyed: bool, target: Dialect) -> String {
    use Dialect::{Mysql, Postgres, SqlServer, Sqlite};
    // MySQL and SQL Server keep lengths and precision in `declared_type`;
    // PostgreSQL and SQLite spell them in the type name itself.
    let p = params(column.declared_type.as_deref().unwrap_or(&column.type_name));
    let len = p.first().copied();
    match column.logical {
        LogicalType::Bool => match target {
            Postgres => "boolean",
            Mysql => "tinyint(1)",
            SqlServer => "bit",
            Sqlite => "integer",
        }
        .into(),
        LogicalType::Int => int_type(&column.type_name, target),
        LogicalType::Decimal => {
            let (precision, scale) = match p.as_slice() {
                [precision, scale, ..] => (*precision, *scale),
                [precision] => (*precision, 0),
                [] => (38, 10),
            };
            match target {
                Postgres if p.is_empty() => "numeric".into(),
                Sqlite => "numeric".into(),
                _ => format!("decimal({}, {})", precision.min(38), scale.min(precision.min(38))),
            }
        }
        LogicalType::Float => match target {
            Postgres => "double precision",
            Mysql => "double",
            SqlServer => "float",
            Sqlite => "real",
        }
        .into(),
        LogicalType::Text | LogicalType::Other => {
            let fixed = column.fixed_char;
            match (target, len) {
                (Sqlite, _) => "text".into(),
                (Postgres, Some(n)) => format!("{}({n})", if fixed { "char" } else { "varchar" }),
                (Postgres, None) => "text".into(),
                (Mysql, Some(n)) if n <= 16_383 => {
                    format!("{}({n})", if fixed && n <= 255 { "char" } else { "varchar" })
                }
                (Mysql, _) if keyed => "varchar(255)".into(),
                (Mysql, _) => "longtext".into(),
                (SqlServer, Some(n)) if n <= 4000 => format!("{}({n})", if fixed { "nchar" } else { "nvarchar" }),
                (SqlServer, _) if keyed => "nvarchar(450)".into(),
                (SqlServer, _) => "nvarchar(max)".into(),
            }
        }
        LogicalType::Bytes => match (target, len) {
            (Postgres, _) => "bytea".into(),
            (Sqlite, _) => "blob".into(),
            (Mysql, Some(n)) if n <= 65_535 => format!("varbinary({n})"),
            (Mysql, _) if keyed => "varbinary(255)".into(),
            (Mysql, _) => "longblob".into(),
            (SqlServer, Some(n)) if n <= 8000 => format!("varbinary({n})"),
            (SqlServer, _) if keyed => "varbinary(900)".into(),
            (SqlServer, _) => "varbinary(max)".into(),
        },
        LogicalType::Date => match target {
            Sqlite => "text",
            _ => "date",
        }
        .into(),
        LogicalType::Time => match target {
            Postgres => "time(6)",
            Mysql => "time(6)",
            SqlServer => "time(7)",
            Sqlite => "text",
        }
        .into(),
        LogicalType::Timestamp => match target {
            Postgres => "timestamp(6)",
            Mysql => "datetime(6)",
            SqlServer => "datetime2(7)",
            Sqlite => "text",
        }
        .into(),
        LogicalType::TimestampTz => match target {
            Postgres => "timestamptz(6)",
            // MySQL has no zoned type; values are written in UTC.
            Mysql => "datetime(6)",
            SqlServer => "datetimeoffset(7)",
            Sqlite => "text",
        }
        .into(),
        LogicalType::Uuid => match target {
            Postgres => "uuid",
            Mysql => "char(36)",
            SqlServer => "uniqueidentifier",
            Sqlite => "text",
        }
        .into(),
        LogicalType::Json => match target {
            Postgres => "jsonb",
            Mysql => "json",
            SqlServer => "nvarchar(max)",
            Sqlite => "text",
        }
        .into(),
    }
}

/// Name the table gets on the target: PostgreSQL to PostgreSQL keeps the
/// source schema; everything else lands in the target's default schema. (A
/// MySQL "schema" is the source database itself and must never be reused.)
pub fn created_name(table: &TableName, keep_schema: bool) -> TableName {
    if keep_schema { table.clone() } else { TableName::new(None, &table.name) }
}

/// The tables `--create-schema` will create, shaped for the target: mapped
/// types, generated columns dropped, foreign keys kept only where the
/// referenced table is created too or already exists, deferrable where the
/// target can defer.
pub fn plan_tables(
    source: &Catalog,
    tables: &[usize],
    existing: &Catalog,
    source_dialect: Dialect,
    target: Dialect,
) -> Vec<Table> {
    let verbatim = source_dialect == target && matches!(target, Dialect::Postgres | Dialect::Sqlite);
    let keep_schema = source_dialect == Dialect::Postgres && target == Dialect::Postgres;
    let qualify = |name: &TableName, from: &Table| match (&name.schema, &from.name.schema) {
        (None, Some(s)) => TableName::new(Some(s), &name.name),
        _ => name.clone(),
    };
    let created: Vec<TableName> = tables.iter().map(|&t| source.tables[t].name.clone()).collect();
    let deferrable = matches!(target, Dialect::Postgres | Dialect::Sqlite);
    tables
        .iter()
        .map(|&t| {
            let table = &source.tables[t];
            let columns = table
                .columns
                .iter()
                .filter(|c| !c.generated)
                .map(|c| Column {
                    type_name: if verbatim { c.type_name.clone() } else { map_type(c, keyed(table, &c.name), target) },
                    identity_always: false,
                    ..c.clone()
                })
                .collect();
            let foreign_keys = table
                .foreign_keys
                .iter()
                .filter_map(|fk| {
                    let full = qualify(&fk.ref_table, table);
                    let target_name = created_name(&full, keep_schema);
                    let ok = created.contains(&full) || existing.find(&target_name).is_some();
                    ok.then(|| trueup_core::ForeignKey { ref_table: target_name, deferrable, ..fk.clone() })
                })
                .collect();
            Table {
                name: created_name(&table.name, keep_schema),
                columns,
                primary_key: table.primary_key.clone(),
                foreign_keys,
                unique: table.unique.clone(),
            }
        })
        .collect()
}

/// DDL for tables from [`plan_tables`]: schemas, tables, then foreign keys
/// (inline on SQLite, which cannot add them later and resolves references
/// at write time).
pub fn render_ddl(tables: &[Table], target: Dialect) -> Vec<String> {
    let mut out = Vec::new();
    if target == Dialect::Postgres {
        let schemas: std::collections::BTreeSet<&str> =
            tables.iter().filter_map(|t| t.name.schema.as_deref()).filter(|s| *s != "public").collect();
        out.extend(schemas.into_iter().map(|s| format!("CREATE SCHEMA IF NOT EXISTS {}", target.ident(s))));
    }
    let list = |cols: &[String]| cols.iter().map(|c| target.ident(c)).collect::<Vec<_>>().join(", ");
    let mut later = Vec::new();
    for table in tables {
        let name = target.table(&table.name);
        let mut parts: Vec<String> = table
            .columns
            .iter()
            .map(|c| format!("{} {}{}", target.ident(&c.name), c.type_name, if c.nullable { "" } else { " NOT NULL" }))
            .collect();
        if !table.primary_key.is_empty() {
            parts.push(format!("PRIMARY KEY ({})", list(&table.primary_key)));
        }
        for u in &table.unique {
            parts.push(format!("UNIQUE ({})", list(u)));
        }
        for fk in &table.foreign_keys {
            let clause = format!(
                "FOREIGN KEY ({}) REFERENCES {} ({}){}",
                list(&fk.columns),
                target.table(&fk.ref_table),
                list(&fk.ref_columns),
                if fk.deferrable { " DEFERRABLE INITIALLY DEFERRED" } else { "" }
            );
            if target == Dialect::Sqlite {
                parts.push(clause);
            } else {
                later.push(format!("ALTER TABLE {name} ADD {clause}"));
            }
        }
        out.push(format!("CREATE TABLE {name} ({})", parts.join(", ")));
    }
    out.extend(later);
    out
}

/// [`plan_tables`] then [`render_ddl`].
pub fn create_tables(
    source: &Catalog,
    tables: &[usize],
    existing: &Catalog,
    source_dialect: Dialect,
    target: Dialect,
) -> Vec<String> {
    render_ddl(&plan_tables(source, tables, existing, source_dialect, target), target)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn col(name: &str, type_name: &str, logical: LogicalType) -> Column {
        Column {
            name: name.into(),
            type_name: type_name.into(),
            logical,
            nullable: true,
            fixed_char: false,
            generated: false,
            identity_always: false,
            declared_type: None,
        }
    }

    #[test]
    fn declared_types_carry_mysql_and_sqlserver_sizes() {
        let mut v = col("email", "varchar", LogicalType::Text);
        v.declared_type = Some("varchar(80)".into());
        assert_eq!(map_type(&v, false, Dialect::Postgres), "varchar(80)");
        let mut n = col("name", "nvarchar", LogicalType::Text);
        n.declared_type = Some("nvarchar(max)".into());
        assert_eq!(map_type(&n, false, Dialect::Postgres), "text");
        let mut d = col("salary", "decimal", LogicalType::Decimal);
        d.declared_type = Some("decimal(24,6)".into());
        assert_eq!(map_type(&d, false, Dialect::SqlServer), "decimal(24, 6)");
    }

    #[test]
    fn types_keep_their_size() {
        let v = col("email", "character varying(80)", LogicalType::Text);
        assert_eq!(map_type(&v, false, Dialect::Mysql), "varchar(80)");
        assert_eq!(map_type(&v, false, Dialect::SqlServer), "nvarchar(80)");
        let t = col("note", "text", LogicalType::Text);
        assert_eq!(map_type(&t, false, Dialect::Mysql), "longtext");
        assert_eq!(map_type(&t, true, Dialect::Mysql), "varchar(255)");
        assert_eq!(map_type(&t, true, Dialect::SqlServer), "nvarchar(450)");
        let d = col("salary", "numeric(10,2)", LogicalType::Decimal);
        assert_eq!(map_type(&d, false, Dialect::SqlServer), "decimal(10, 2)");
        assert_eq!(map_type(&col("n", "numeric", LogicalType::Decimal), false, Dialect::Postgres), "numeric");
        assert_eq!(map_type(&col("id", "bigint", LogicalType::Int), false, Dialect::Mysql), "bigint");
        assert_eq!(map_type(&col("id", "int4", LogicalType::Int), false, Dialect::Sqlite), "integer");
        assert_eq!(
            map_type(&col("at", "timestamptz", LogicalType::TimestampTz), false, Dialect::SqlServer),
            "datetimeoffset(7)"
        );
    }

    #[test]
    fn foreign_keys_come_after_tables_except_on_sqlite() {
        let mut dept = Table {
            name: TableName::new(Some("public"), "dept"),
            columns: vec![col("id", "integer", LogicalType::Int), col("head_id", "integer", LogicalType::Int)],
            primary_key: vec!["id".into()],
            foreign_keys: vec![trueup_core::ForeignKey {
                name: "f".into(),
                columns: vec!["head_id".into()],
                ref_table: TableName::new(None, "emp"),
                ref_columns: vec!["id".into()],
                deferrable: true,
            }],
            unique: vec![],
        };
        dept.columns[0].nullable = false;
        let emp = Table {
            name: TableName::new(Some("public"), "emp"),
            columns: vec![col("id", "integer", LogicalType::Int)],
            primary_key: vec!["id".into()],
            foreign_keys: vec![],
            unique: vec![],
        };
        let source = Catalog { tables: vec![dept, emp] };
        let my = create_tables(&source, &[0, 1], &Catalog::default(), Dialect::Postgres, Dialect::Mysql);
        assert_eq!(my.len(), 3);
        assert!(
            my[0].starts_with("CREATE TABLE `dept` (`id` int NOT NULL, `head_id` int, PRIMARY KEY (`id`))"),
            "{}",
            my[0]
        );
        assert!(my[2].starts_with("ALTER TABLE `dept` ADD FOREIGN KEY (`head_id`) REFERENCES `emp`"), "{}", my[2]);
        let lite = create_tables(&source, &[0, 1], &Catalog::default(), Dialect::Postgres, Dialect::Sqlite);
        assert_eq!(lite.len(), 2);
        assert!(lite[0].contains("DEFERRABLE INITIALLY DEFERRED"));
        let pg = create_tables(&source, &[0], &Catalog::default(), Dialect::Postgres, Dialect::Postgres);
        assert_eq!(pg.len(), 1, "emp is neither created nor present: no foreign key");
        assert!(pg[0].starts_with("CREATE TABLE \"public\".\"dept\" (\"id\" integer NOT NULL"), "{}", pg[0]);
    }
}
