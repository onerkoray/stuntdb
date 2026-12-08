//! The `stunt.toml` model.
//!
//! ```toml
//! source = "postgres://reader@prod/shop"
//! target = "sqlite:shop-slice.db"
//!
//! [[root]]
//! table = "customer"
//! where = "country = 'TR'"
//! limit = 500
//!
//! [[root]]
//! table = "country"          # every row
//!
//! [follow]
//! children = 1               # orders of the chosen customers, not their reviews' replies
//! skip = ["audit_log"]
//!
//! [[reference]]              # a relation the schema does not declare
//! table = "payment"
//! columns = ["customer_ref"]
//! ref_table = "customer"
//! ref_columns = ["id"]
//!
//! [mask]
//! key_env = "STUNT_KEY"
//!
//! [mask.columns]
//! "customer.email" = "email"
//! "customer.full_name" = "full_name"
//! "customer.phone" = "digits"
//! ```

use std::collections::BTreeMap;
use std::path::Path;

use serde::Deserialize;
use stunt_mask::Rule;
use trueup_core::TableName;

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("cannot read {path}")]
    Read { path: String, source: std::io::Error },
    #[error("invalid configuration")]
    Parse(#[from] toml::de::Error),
    #[error("mask column `{0}` must be written as \"table.column\" or \"schema.table.column\"")]
    MaskColumn(String),
    #[error("mask column `{column}`")]
    MaskRule { column: String, source: stunt_mask::MaskError },
    #[error("{0}")]
    Invalid(String),
}

pub type Result<T, E = ConfigError> = std::result::Result<T, E>;

/// A parsed, validated `stunt.toml`.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Connection URL; the CLI's `--source` wins.
    pub source: Option<String>,
    /// Connection URL; the CLI's `--target` wins.
    pub target: Option<String>,
    /// Schemas to read (engine default when empty).
    #[serde(default)]
    pub schemas: Vec<String>,
    #[serde(default, rename = "root")]
    pub roots: Vec<Root>,
    #[serde(default)]
    pub follow: Follow,
    #[serde(default, rename = "reference")]
    pub references: Vec<Reference>,
    #[serde(default)]
    pub mask: Mask,
}

/// Where a subset starts.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Root {
    pub table: String,
    /// SQL predicate in the source engine's dialect; every row when absent.
    #[serde(rename = "where")]
    pub filter: Option<String>,
    /// At most this many rows, lowest primary keys first.
    pub limit: Option<usize>,
}

/// How far the subset grows from its roots.
///
/// Parents (rows a chosen row points to) are always followed: without them
/// the copy would break its foreign keys. Children (rows that point to a
/// chosen row) are followed `children` levels down from the roots.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Follow {
    #[serde(default = "one")]
    pub children: usize,
    /// Tables never entered as children (logs, audit trails).
    #[serde(default)]
    pub skip: Vec<String>,
}

impl Default for Follow {
    fn default() -> Self {
        Self { children: 1, skip: Vec::new() }
    }
}

fn one() -> usize {
    1
}

/// A foreign key the schema does not declare.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reference {
    pub table: String,
    pub columns: Vec<String>,
    pub ref_table: String,
    pub ref_columns: Vec<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mask {
    /// Environment variable holding the masking key.
    #[serde(default = "default_key_env")]
    pub key_env: String,
    /// `"table.column" = "rule"`.
    #[serde(default)]
    pub columns: BTreeMap<String, String>,
}

impl Default for Mask {
    fn default() -> Self {
        Self { key_env: default_key_env(), columns: BTreeMap::new() }
    }
}

fn default_key_env() -> String {
    "STUNT_KEY".to_owned()
}

/// One masked column, parsed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MaskedColumn {
    pub table: TableName,
    pub column: String,
    pub rule: Rule,
}

impl Config {
    pub fn load(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path)
            .map_err(|source| ConfigError::Read { path: path.display().to_string(), source })?;
        Self::parse(&text)
    }

    pub fn parse(text: &str) -> Result<Self> {
        let config: Config = toml::from_str(text)?;
        config.validate()?;
        Ok(config)
    }

    fn validate(&self) -> Result<()> {
        if self.roots.is_empty() {
            return Err(ConfigError::Invalid("at least one [[root]] is needed".into()));
        }
        for root in &self.roots {
            if root.limit == Some(0) {
                return Err(ConfigError::Invalid(format!("root `{}` has limit = 0", root.table)));
            }
        }
        for r in &self.references {
            if r.columns.is_empty() || r.columns.len() != r.ref_columns.len() {
                return Err(ConfigError::Invalid(format!(
                    "reference {} → {}: columns and ref_columns must be non-empty and the same length",
                    r.table, r.ref_table
                )));
            }
        }
        self.masked_columns().map(|_| ())
    }

    /// Masking rules, parsed. `keep` entries are dropped.
    pub fn masked_columns(&self) -> Result<Vec<MaskedColumn>> {
        let mut out = Vec::new();
        for (spec, rule) in &self.mask.columns {
            let Some((table, column)) = spec.rsplit_once('.') else {
                return Err(ConfigError::MaskColumn(spec.clone()));
            };
            if table.is_empty() || column.is_empty() {
                return Err(ConfigError::MaskColumn(spec.clone()));
            }
            let rule: Rule = rule.parse().map_err(|source| ConfigError::MaskRule { column: spec.clone(), source })?;
            if rule.masks() {
                out.push(MaskedColumn { table: TableName::parse(table), column: column.to_owned(), rule });
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn the_documented_example_parses() {
        let doc = include_str!("lib.rs");
        let example: String = doc
            .lines()
            .skip_while(|l| !l.starts_with("//! ```toml"))
            .skip(1)
            .take_while(|l| !l.starts_with("//! ```"))
            .map(|l| l.strip_prefix("//! ").unwrap_or("").to_owned() + "\n")
            .collect();
        let c = Config::parse(&example).unwrap();
        assert_eq!(c.roots.len(), 2);
        assert_eq!(c.roots[0].filter.as_deref(), Some("country = 'TR'"));
        assert_eq!(c.follow.skip, ["audit_log"]);
        let masked = c.masked_columns().unwrap();
        assert_eq!(masked.len(), 3);
        assert_eq!(masked[0].table, TableName::parse("customer"));
        assert_eq!(masked[0].rule, Rule::Email);
    }

    #[test]
    fn mistakes_are_explained() {
        assert!(Config::parse("").unwrap_err().to_string().contains("[[root]]"));
        let unknown = Config::parse("[[root]]\ntable = \"a\"\nwher = \"x\"").unwrap_err();
        let chain = |e: &ConfigError| match std::error::Error::source(e) {
            Some(inner) => format!("{e}: {inner}"),
            None => e.to_string(),
        };
        assert!(chain(&unknown).contains("wher"), "{unknown}");
        let rule = Config::parse("[[root]]\ntable = \"a\"\n[mask.columns]\n\"a.b\" = \"phone\"").unwrap_err();
        assert!(rule.to_string().contains("a.b"), "{rule}");
        let col = Config::parse("[[root]]\ntable = \"a\"\n[mask.columns]\nemail = \"email\"").unwrap_err();
        assert!(matches!(col, ConfigError::MaskColumn(_)));
    }

    #[test]
    fn schema_qualified_columns() {
        let c = Config::parse(
            "[[root]]\ntable = \"a\"\n[mask.columns]\n\"sales.customer.email\" = \"email\"\n\"a.b\" = \"keep\"",
        )
        .unwrap();
        let m = c.masked_columns().unwrap();
        assert_eq!(m.len(), 1);
        assert_eq!(m[0].table, TableName::new(Some("sales"), "customer"));
    }
}
