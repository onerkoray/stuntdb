//! `stunt`: copy a referentially complete, masked slice of a database.

use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use serde::Serialize;
use std::collections::BTreeMap;
use stunt_core::Config;
use stunt_mask::Masker;

use stunt_cert::{Certificate, Inputs, Status, certify};
use stunt_subset::{
    Graph, MaskObservations, MaskedColumnReport, SubsetStats, check_target, cycle_guards, mask_slices, plan_masks,
    plan_tables, refresh_plan, render_ddl, sequence_resets, subset, target_table, to_plan,
};
use trueup_connect::Connection;
use trueup_plan::Endpoint;

#[derive(Debug, Parser)]
#[command(name = "stunt", version, about = "Production-shaped data, without production data.")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Reads the subset, masks it and writes it to the target.
    Run(RunArgs),
}

#[derive(Debug, clap::Args)]
struct RunArgs {
    /// Configuration file.
    #[arg(short, long, default_value = "stunt.toml")]
    config: PathBuf,
    /// Source URL (overrides the file).
    #[arg(long, env = "STUNT_SOURCE", hide_env_values = true)]
    source: Option<String>,
    /// Target URL (overrides the file).
    #[arg(long, env = "STUNT_TARGET", hide_env_values = true)]
    target: Option<String>,
    /// Writes the inserts as a SQL script instead of running them.
    #[arg(long, value_name = "FILE")]
    script: Option<PathBuf>,
    /// Reads and masks, prints what would be written, touches no target.
    #[arg(long, conflicts_with = "script")]
    dry_run: bool,
    /// Writes into target tables that already hold rows.
    #[arg(long, conflicts_with = "refresh")]
    append: bool,
    /// Updates an earlier copy in place: inserts rows that joined the
    /// slice, updates changed ones, deletes rows that left it.
    #[arg(long)]
    refresh: bool,
    /// Creates source tables missing from the target (types mapped across
    /// engines; keys and foreign keys kept; no defaults, checks or indexes).
    #[arg(long)]
    create_schema: bool,
    /// Writes the run report as JSON.
    #[arg(long, value_name = "FILE")]
    report: Option<PathBuf>,
    /// Writes the certificate as JSON (it is also part of the report).
    #[arg(long, value_name = "FILE")]
    certificate: Option<PathBuf>,
    /// Writes the copy even when the certificate fails.
    #[arg(long)]
    ignore_certificate: bool,
}

/// Exit code when the certificate fails and nothing was written.
const CERTIFICATE_FAILED: u8 = 3;

#[derive(Debug)]
struct CertificateFailed(Vec<&'static str>);

impl std::fmt::Display for CertificateFailed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "certificate failed ({}); nothing was written. Fix the configuration or pass --ignore-certificate",
            self.0.join(", ")
        )
    }
}

impl std::error::Error for CertificateFailed {}

#[derive(Debug, Serialize)]
struct Report {
    format: &'static str,
    stunt: &'static str,
    created_at: String,
    source: String,
    target: Option<String>,
    /// Public name of the masking key; the key itself is never written.
    key_id: Option<String>,
    tables: Vec<TableReport>,
    masked: Vec<MaskedColumnReport>,
    stats: SubsetStats,
    certificate: Certificate,
    #[serde(skip_serializing_if = "Option::is_none")]
    refresh: Option<RefreshReport>,
    written: Option<u64>,
}

#[derive(Debug, Serialize)]
struct RefreshReport {
    inserts: usize,
    updates: usize,
    deletes: usize,
    unchanged: usize,
}

#[derive(Debug, Serialize)]
struct TableReport {
    table: String,
    rows: usize,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let runtime = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("stunt: {e}");
            return ExitCode::from(2);
        }
    };
    let result = match cli.command {
        Command::Run(args) => runtime.block_on(run(args)),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("stunt: {e:#}");
            if e.downcast_ref::<CertificateFailed>().is_some() {
                ExitCode::from(CERTIFICATE_FAILED)
            } else {
                ExitCode::from(2)
            }
        }
    }
}

async fn run(args: RunArgs) -> Result<()> {
    let config = Config::load(&args.config)?;
    let source_url = args.source.or_else(|| config.source.clone()).context("no source: set `source` or --source")?;
    let target_url = args.target.or_else(|| config.target.clone());
    if !args.dry_run && target_url.is_none() {
        bail!("no target: set `target` or --target (or use --dry-run)");
    }

    let masked = config.masked_columns()?;
    let masker = if masked.is_empty() {
        None
    } else {
        let key = std::env::var(&config.mask.key_env)
            .with_context(|| format!("masking needs a key in ${}", config.mask.key_env))?;
        Some(Masker::new(key.as_bytes())?)
    };

    let mut source = Connection::open(&source_url).await?;
    let catalog = source.catalog(&config.schemas).await?;
    let graph = Graph::build(&catalog, &config.references)?;
    let mask_plan = plan_masks(&catalog, &graph, &masked)?;

    source.begin_snapshot().await?;
    let (mut slices, stats) = subset(&mut source, &catalog, &graph, &config).await?;
    let mut source_counts = BTreeMap::new();
    for spec in &config.certificate.distribution {
        let Some((table, column)) = stunt_core::split_column(spec) else { continue };
        let Some(t) = catalog.tables.iter().position(|x| Some(x) == catalog.find(&table)) else { continue };
        let Some(c) = catalog.tables[t].column_index(&column) else { continue };
        let counts = source.value_counts(&catalog.tables[t], &column, 100).await?;
        source_counts.insert((t, c), counts);
    }
    source.end_snapshot().await?;

    let (masked_report, observed) = match &masker {
        Some(m) => mask_slices(&catalog, &mask_plan, m, &mut slices)?,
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

    let tables: Vec<TableReport> = slices
        .iter()
        .map(|s| TableReport { table: catalog.tables[s.table].name.to_string(), rows: s.rows.len() })
        .collect();
    let total: usize = tables.iter().map(|t| t.rows).sum();
    for t in &tables {
        eprintln!("{:>10}  {}", t.rows, t.table);
    }
    eprintln!("{total:>10}  rows in {} table(s), {} read(s)", tables.len(), stats.reads);
    for check in &certificate.checks {
        let mark = match check.status {
            Status::Pass => "pass",
            Status::Warn => "WARN",
            Status::Fail => "FAIL",
            Status::Skipped => "skip",
        };
        eprintln!("{mark:>10}  {}: {}", check.name, check.summary);
        for f in &check.findings {
            let at = f.column.as_ref().map(|c| format!("{}.{c}", f.table)).unwrap_or_else(|| f.table.clone());
            eprintln!("{:>10}  {at}: {} ({})", "", f.detail, f.count);
        }
    }
    eprintln!("{:>10}  {}", "note", certificate.classification.note());
    if let Some(path) = &args.certificate {
        let json = serde_json::to_string_pretty(&certificate)?;
        std::fs::write(path, json + "\n").with_context(|| format!("writing {}", path.display()))?;
    }
    let blocked = !certificate.passed && !args.ignore_certificate;

    let mut report = Report {
        format: "stunt.report/1",
        stunt: env!("CARGO_PKG_VERSION"),
        created_at: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        source: source.display(),
        target: None,
        key_id: masker.as_ref().map(Masker::key_id),
        tables,
        masked: masked_report,
        stats,
        certificate,
        refresh: None,
        written: None,
    };

    if blocked {
        write_report(args.report.as_deref(), &report)?;
        return Err(CertificateFailed(report.certificate.failed().map(|c| c.name).collect()).into());
    }

    if let (false, Some(url)) = (args.dry_run, target_url) {
        let mut target = Connection::open(&url).await?;
        report.target = Some(target.display());
        let target_schemas = config
            .target_schemas
            .clone()
            .unwrap_or_else(|| if source.engine() == target.engine() { config.schemas.clone() } else { Vec::new() });
        let mut target_catalog = target.catalog(&target_schemas).await?;
        let mut ddl = Vec::new();
        if args.create_schema {
            let missing: Vec<usize> = (0..catalog.tables.len())
                .filter(|&t| target_table(&target_catalog, &catalog.tables[t].name).is_err())
                .collect();
            if !missing.is_empty() {
                let planned = plan_tables(&catalog, &missing, &target_catalog, source.dialect(), target.dialect());
                ddl = render_ddl(&planned, target.dialect());
                if args.script.is_none() {
                    target.execute(&ddl, &[]).await.context("creating the target schema")?;
                    target_catalog = target.catalog(&target_schemas).await?;
                    eprintln!("created {} table(s) on {}", planned.len(), target.display());
                } else {
                    target_catalog.tables.extend(planned);
                }
            }
        }
        let source_end = Endpoint { engine: source.engine().to_owned(), display: source.display() };
        let target_end = Endpoint { engine: target.engine().to_owned(), display: target.display() };
        let plan = if args.refresh {
            let (plan, counts) = refresh_plan(
                &mut target,
                &catalog,
                &slices,
                &target_catalog,
                source_end,
                target_end,
                report.created_at.clone(),
            )
            .await?;
            eprintln!(
                "refresh: {} insert(s), {} update(s), {} delete(s), {} row(s) unchanged",
                counts.inserts, counts.updates, counts.deletes, counts.unchanged
            );
            report.refresh = Some(RefreshReport {
                inserts: counts.inserts,
                updates: counts.updates,
                deletes: counts.deletes,
                unchanged: counts.unchanged,
            });
            plan
        } else {
            to_plan(&catalog, &slices, &target_catalog, source_end, target_end, report.created_at.clone())?
        };
        let dialect = target.dialect();
        let (guard_before, mut after) = cycle_guards(&plan, dialect);
        after.extend(sequence_resets(&plan, &target_catalog, dialect));
        if let Some(path) = &args.script {
            let mut sql: String = ddl.iter().chain(&guard_before).map(|s| format!("{s};\n")).collect();
            sql.push_str(&trueup_sql::render_script(&plan, dialect));
            for r in &after {
                sql.push_str(&r.sql);
                sql.push_str(";\n");
            }
            std::fs::write(path, sql).with_context(|| format!("writing {}", path.display()))?;
            eprintln!("script written to {}", path.display());
        } else {
            if !args.append && !args.refresh {
                let check = check_target(&mut target, &target_catalog, &catalog, &slices).await?;
                if let Some((table, rows)) = check.nonempty.first() {
                    bail!(
                        "target table {table} already holds {rows} row(s); empty it or pass --append ({} table(s) not empty)",
                        check.nonempty.len()
                    );
                }
            }
            let mut prologue = trueup_sql::prologue(&plan, dialect);
            prologue.extend(guard_before);
            let mut statements = trueup_sql::render_plan(&plan, dialect);
            statements.extend(after);
            let done = target.execute(&prologue, &statements).await?;
            eprintln!("wrote {} row(s) to {}", done.rows, target.display());
            report.written = Some(done.rows);
        }
    }

    write_report(args.report.as_deref(), &report)
}

fn write_report(path: Option<&std::path::Path>, report: &Report) -> Result<()> {
    if let Some(path) = path {
        let json = serde_json::to_string_pretty(report)?;
        std::fs::write(path, json + "\n").with_context(|| format!("writing {}", path.display()))?;
    }
    Ok(())
}
