//! `stunt`: copy a referentially complete, masked slice of a database.

use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use serde::Serialize;
use stunt_core::Config;
use stunt_mask::Masker;
use stunt_subset::{Graph, MaskedColumnReport, SubsetStats, check_target, mask_slices, plan_masks, subset, to_plan};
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
    #[arg(long)]
    append: bool,
    /// Writes the run report as JSON.
    #[arg(long, value_name = "FILE")]
    report: Option<PathBuf>,
}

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
    written: Option<u64>,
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
            ExitCode::from(2)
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
    source.end_snapshot().await?;

    let masked_report = match &masker {
        Some(m) => mask_slices(&catalog, &mask_plan, m, &mut slices)?,
        None => Vec::new(),
    };

    let tables: Vec<TableReport> = slices
        .iter()
        .map(|s| TableReport { table: catalog.tables[s.table].name.to_string(), rows: s.rows.len() })
        .collect();
    let total: usize = tables.iter().map(|t| t.rows).sum();
    for t in &tables {
        eprintln!("{:>10}  {}", t.rows, t.table);
    }
    eprintln!("{total:>10}  rows in {} table(s), {} read(s)", tables.len(), stats.reads);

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
        written: None,
    };

    if let (false, Some(url)) = (args.dry_run, target_url) {
        let mut target = Connection::open(&url).await?;
        report.target = Some(target.display());
        let target_catalog = target.catalog(&config.schemas).await?;
        let plan = to_plan(
            &catalog,
            &slices,
            &target_catalog,
            Endpoint { engine: source.engine().to_owned(), display: source.display() },
            Endpoint { engine: target.engine().to_owned(), display: target.display() },
            report.created_at.clone(),
        )?;
        if let Some(path) = &args.script {
            let sql = trueup_sql::render_script(&plan, target.dialect());
            std::fs::write(path, sql).with_context(|| format!("writing {}", path.display()))?;
            eprintln!("script written to {}", path.display());
        } else {
            if !args.append {
                let check = check_target(&mut target, &target_catalog, &catalog, &slices).await?;
                if let Some((table, rows)) = check.nonempty.first() {
                    bail!(
                        "target table {table} already holds {rows} row(s); empty it or pass --append ({} table(s) not empty)",
                        check.nonempty.len()
                    );
                }
            }
            let done = target.execute_plan(&plan).await?;
            eprintln!("wrote {} row(s) to {}", done.rows, target.display());
            report.written = Some(done.rows);
        }
    }

    if let Some(path) = &args.report {
        let json = serde_json::to_string_pretty(&report)?;
        std::fs::write(path, json + "\n").with_context(|| format!("writing {}", path.display()))?;
    }
    Ok(())
}
