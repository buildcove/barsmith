use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow};
use clap::{Args, Parser, Subcommand};
use serde::Serialize;

use crate::artifact::{
    CommandRecord, DataRunPaths, data_run_paths, dataset_id_from_path, default_run_id,
    fingerprint_file, fingerprint_path, path_for_json, prepare_start_files, write_checksums,
    write_json_atomic, write_registry_record, write_text_atomic,
};
use crate::backadjust::backadjust_from_contracts;
use crate::contract::{
    BarMap, ContractMap, discover_contract_csvs, maps_from_resampled, read_contract_map,
    select_contracts_by_coverage, select_contracts_by_tv_match,
};
use crate::csv_io::{read_ohlcv_csv, summarize_csv, write_ohlcv_csv};
use crate::dbn_io::{is_dbn_path, read_ohlcv_by_symbol};
use crate::hybrid_tail::{
    HybridTailValidation, summary_lines as hybrid_summary_lines, validate_hybrid_tail_files,
    write_hybrid_tail_output,
};
use crate::manifest::DataManifest;
use crate::mismatch::{collect_ohlcv_mismatch_details, write_ohlcv_mismatch_details_csv};
use crate::ohlcv::{OhlcvBar, TickSpec};
use crate::parity::validate_tv_backadjusted_parity;
use crate::report::summary_markdown;
use crate::resample::{Timeframe, resample_bars, resample_csv};
use crate::rolls::{RollSchedule, infer_tv_rolls, read_roll_schedule};
use crate::stitch::{StitchValidation, stitch_bars, validate_stitch};
use crate::tv_extend::{TvExtensionValidation, validate_tv_extension, write_tv_extension_output};
use crate::validate::{ValidationFinding, ValidationReport, ValidationStatus};

const DEFAULT_RUNS_ROOT: &str = "runs/artifacts";
const DEFAULT_REGISTRY_DIR: &str = "runs/registry";
const DEFAULT_TICK_SIZE: &str = "0.25";

#[derive(Parser, Debug)]
#[command(
    name = "barsmith_data",
    about = "Rust-native market-data validation, backadjustment, and stitching for Barsmith"
)]
pub struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand, Debug)]
enum Command {
    /// Summarize an OHLCV CSV and write audit artifacts.
    #[command(name = "inspect")]
    Inspect(InspectArgs),
    /// Infer TradingView additive roll segments from raw/backadjusted exports.
    #[command(name = "tv-rolls")]
    TvRolls(TvRollsArgs),
    /// Compare TradingView raw continuous data against Databento raw contracts.
    #[command(name = "validate-raw")]
    ValidateRaw(ValidateRawArgs),
    /// Generate a TradingView-style backadjusted CSV from Databento contracts.
    #[command(name = "backadjust-databento")]
    BackadjustDatabento(BackadjustDatabentoArgs),
    /// Validate or write canonical stitched datasets.
    #[command(subcommand, name = "stitch")]
    Stitch(StitchCommand),
    /// Validate or write byte-preserving extensions from newer TradingView exports.
    #[command(subcommand, name = "tv-extend")]
    TvExtend(TvExtendCommand),
    /// Validate or write Databento-prefix and TradingView-tail datasets.
    #[command(subcommand, name = "hybrid-tv-tail")]
    HybridTvTail(HybridTvTailCommand),
}

#[derive(Subcommand, Debug)]
enum StitchCommand {
    /// Validate whether an incoming CSV can extend a base canonical CSV.
    #[command(name = "validate")]
    Validate(StitchValidateArgs),
    /// Write a stitched CSV from a passing stitch validation report.
    #[command(name = "write")]
    Write(StitchWriteArgs),
}

#[derive(Subcommand, Debug)]
enum TvExtendCommand {
    /// Validate whether a newer TradingView backadjusted CSV can extend a base file.
    #[command(name = "validate")]
    Validate(TvExtendValidateArgs),
    /// Write a TV extension from a passing validation report.
    #[command(name = "write")]
    Write(TvExtendWriteArgs),
}

#[derive(Subcommand, Debug)]
enum HybridTvTailCommand {
    /// Validate a Databento candidate against a TradingView tail source.
    #[command(name = "validate")]
    Validate(HybridTailValidateArgs),
    /// Write a hybrid output from a passing hybrid validation report.
    #[command(name = "write")]
    Write(HybridTailWriteArgs),
}

#[derive(Args, Debug, Clone)]
struct RunArgs {
    #[arg(long = "dataset-id")]
    dataset_id: Option<String>,
    #[arg(long = "run-id")]
    run_id: Option<String>,
    #[arg(long = "runs-root", default_value = DEFAULT_RUNS_ROOT)]
    runs_root: PathBuf,
    #[arg(long = "registry-dir", default_value = DEFAULT_REGISTRY_DIR)]
    registry_dir: PathBuf,
    #[arg(long = "tick-size", default_value = DEFAULT_TICK_SIZE)]
    tick_size: String,
    #[arg(
        long = "force-run",
        default_value_t = false,
        help = "Replace an existing data artifact folder for this dataset-id/run-id"
    )]
    force_run: bool,
}

#[derive(Args, Debug)]
struct InspectArgs {
    #[arg(long = "input")]
    input: PathBuf,
    #[command(flatten)]
    run: RunArgs,
}

#[derive(Args, Debug)]
struct TvRollsArgs {
    #[arg(long = "raw")]
    raw: PathBuf,
    #[arg(long = "backadjusted")]
    backadjusted: PathBuf,
    #[arg(long = "allow-volume-mismatches", default_value_t = 0)]
    allow_volume_mismatches: usize,
    #[command(flatten)]
    run: RunArgs,
}

#[derive(Args, Debug)]
struct ValidateRawArgs {
    #[arg(long = "tv-raw")]
    tv_raw: PathBuf,
    #[arg(long = "databento")]
    databento: PathBuf,
    #[arg(long = "tv-rolls")]
    tv_rolls: PathBuf,
    #[arg(long = "timeframe", default_value = "30m")]
    timeframe: String,
    #[arg(long = "allow-volume-mismatches", default_value_t = 0)]
    allow_volume_mismatches: usize,
    #[arg(long = "allow-price-mismatches", default_value_t = 0)]
    allow_price_mismatches: usize,
    #[arg(long = "require-full-tv-coverage", default_value_t = false)]
    require_full_tv_coverage: bool,
    #[command(flatten)]
    run: RunArgs,
}

#[derive(Args, Debug)]
struct BackadjustDatabentoArgs {
    #[arg(long = "databento")]
    databento: PathBuf,
    #[arg(long = "tv-rolls")]
    tv_rolls: PathBuf,
    #[arg(long = "contract-map")]
    contract_map: Option<PathBuf>,
    #[arg(long = "timeframe", default_value = "30m")]
    timeframe: String,
    #[arg(long = "output")]
    output: PathBuf,
    #[arg(
        long = "tv-backadjusted-parity",
        help = "Validate Databento-generated output against this TradingView backadjusted CSV without copying TradingView rows"
    )]
    tv_backadjusted_parity: Option<PathBuf>,
    #[arg(
        long = "tv-backadjusted-tail",
        help = "Append TradingView rows after the final Databento-covered timestamp"
    )]
    tv_backadjusted_tail: Option<PathBuf>,
    #[arg(long = "allow-prefix-price-mismatches", default_value_t = 0)]
    allow_prefix_price_mismatches: usize,
    #[arg(long = "allow-prefix-volume-mismatches", default_value_t = 0)]
    allow_prefix_volume_mismatches: usize,
    #[arg(long = "force", default_value_t = false)]
    force: bool,
    #[command(flatten)]
    run: RunArgs,
}

#[derive(Args, Debug)]
struct StitchValidateArgs {
    #[arg(long = "base")]
    base: PathBuf,
    #[arg(long = "incoming")]
    incoming: PathBuf,
    #[command(flatten)]
    run: RunArgs,
}

#[derive(Args, Debug)]
struct StitchWriteArgs {
    #[arg(long = "validation-report")]
    validation_report: PathBuf,
    #[arg(long = "output")]
    output: PathBuf,
    #[arg(long = "force", default_value_t = false)]
    force: bool,
    #[command(flatten)]
    run: RunArgs,
}

#[derive(Args, Debug)]
struct TvExtendValidateArgs {
    #[arg(long = "base")]
    base: PathBuf,
    #[arg(long = "incoming-tv-backadjusted")]
    incoming_tv_backadjusted: PathBuf,
    #[command(flatten)]
    run: RunArgs,
}

#[derive(Args, Debug)]
struct TvExtendWriteArgs {
    #[arg(long = "validation-report")]
    validation_report: PathBuf,
    #[arg(long = "output")]
    output: PathBuf,
    #[arg(long = "force", default_value_t = false)]
    force: bool,
    #[command(flatten)]
    run: RunArgs,
}

#[derive(Args, Debug)]
struct HybridTailValidateArgs {
    #[arg(long = "databento-candidate")]
    databento_candidate: PathBuf,
    #[arg(long = "tv-backadjusted")]
    tv_backadjusted: PathBuf,
    #[arg(long = "allow-prefix-price-mismatches", default_value_t = 0)]
    allow_prefix_price_mismatches: usize,
    #[arg(long = "allow-prefix-volume-mismatches", default_value_t = 0)]
    allow_prefix_volume_mismatches: usize,
    #[command(flatten)]
    run: RunArgs,
}

#[derive(Args, Debug)]
struct HybridTailWriteArgs {
    #[arg(long = "validation-report")]
    validation_report: PathBuf,
    #[arg(long = "output")]
    output: PathBuf,
    #[arg(long = "force", default_value_t = false)]
    force: bool,
    #[command(flatten)]
    run: RunArgs,
}

pub fn run(cli: Cli) -> Result<()> {
    match cli.command {
        Command::Inspect(args) => run_inspect(args),
        Command::TvRolls(args) => run_tv_rolls(args),
        Command::ValidateRaw(args) => run_validate_raw(args),
        Command::BackadjustDatabento(args) => run_backadjust_databento(args),
        Command::Stitch(StitchCommand::Validate(args)) => run_stitch_validate(args),
        Command::Stitch(StitchCommand::Write(args)) => run_stitch_write(args),
        Command::TvExtend(TvExtendCommand::Validate(args)) => run_tv_extend_validate(args),
        Command::TvExtend(TvExtendCommand::Write(args)) => run_tv_extend_write(args),
        Command::HybridTvTail(HybridTvTailCommand::Validate(args)) => {
            run_hybrid_tail_validate(args)
        }
        Command::HybridTvTail(HybridTvTailCommand::Write(args)) => run_hybrid_tail_write(args),
    }
}

fn run_inspect(args: InspectArgs) -> Result<()> {
    let tick_spec = TickSpec::parse(&args.run.tick_size)?;
    let dataset_id = args
        .run
        .dataset_id
        .clone()
        .unwrap_or_else(|| dataset_id_from_path(&args.input));
    let run_id = args
        .run
        .run_id
        .clone()
        .unwrap_or_else(|| default_run_id("inspect"));
    let (paths, command) = start_run("inspect", &dataset_id, &run_id, &args.run)?;

    let summary = summarize_csv(&args.input, tick_spec)?;
    let mut report = ValidationReport::new(
        "inspect",
        format!(
            "{} rows inspected from {}",
            summary.rows,
            args.input.display()
        ),
    );
    report.warn_if(
        summary.duplicate_timestamps > 0,
        "duplicate-timestamps",
        format!(
            "{} duplicate timestamps found",
            summary.duplicate_timestamps
        ),
    );
    report.warn_if(
        summary.non_monotonic_rows > 0,
        "non-monotonic-timestamps",
        format!(
            "{} non-monotonic timestamp rows found",
            summary.non_monotonic_rows
        ),
    );

    write_json_atomic(&paths.artifact_dir.join("inspect_report.json"), &summary)?;
    let mut manifest = DataManifest::new(
        "inspect",
        &dataset_id,
        &run_id,
        command.created_at,
        report.status,
    );
    manifest.sources.push(fingerprint_file(&args.input)?);
    manifest.outputs.push("inspect_report.json".to_string());

    finish_run(
        &paths,
        &command,
        report.status,
        manifest,
        &report,
        "Barsmith Data Inspect",
        vec![format!("input: `{}`", path_for_json(&args.input))],
    )?;
    Ok(())
}

fn run_tv_rolls(args: TvRollsArgs) -> Result<()> {
    let tick_spec = TickSpec::parse(&args.run.tick_size)?;
    let dataset_id = args
        .run
        .dataset_id
        .clone()
        .unwrap_or_else(|| dataset_id_from_path(&args.raw));
    let run_id = args
        .run
        .run_id
        .clone()
        .unwrap_or_else(|| default_run_id("infer_tv_rolls"));
    let (paths, command) = start_run("tv-rolls", &dataset_id, &run_id, &args.run)?;

    let raw = read_ohlcv_csv(&args.raw, tick_spec)?;
    let backadjusted = read_ohlcv_csv(&args.backadjusted, tick_spec)?;
    let (schedule, report) =
        infer_tv_rolls(&raw, &backadjusted, tick_spec, args.allow_volume_mismatches);
    write_json_atomic(&paths.artifact_dir.join("tv_rolls.json"), &schedule)?;
    write_rolls_csv(&paths.artifact_dir.join("tv_rolls.csv"), &schedule)?;
    write_json_atomic(&paths.artifact_dir.join("validation_report.json"), &report)?;

    let mut manifest = DataManifest::new(
        "tv-rolls",
        &dataset_id,
        &run_id,
        command.created_at,
        report.status,
    );
    manifest.sources.push(fingerprint_file(&args.raw)?);
    manifest.sources.push(fingerprint_file(&args.backadjusted)?);
    manifest.outputs.extend([
        "tv_rolls.json".to_string(),
        "tv_rolls.csv".to_string(),
        "validation_report.json".to_string(),
    ]);

    finish_run(
        &paths,
        &command,
        report.status,
        manifest,
        &report,
        "TradingView Roll Inference",
        vec![format!("segments inferred: {}", schedule.segments.len())],
    )?;
    ensure_not_fail(report.status)
}

fn run_validate_raw(args: ValidateRawArgs) -> Result<()> {
    let tick_spec = TickSpec::parse(&args.run.tick_size)?;
    let timeframe = Timeframe::parse(&args.timeframe)?;
    let dataset_id = args
        .run
        .dataset_id
        .clone()
        .unwrap_or_else(|| "databento_raw_parity".to_string());
    let run_id = args
        .run
        .run_id
        .clone()
        .unwrap_or_else(|| default_run_id("validate_raw"));
    let (paths, command) = start_run("validate-raw", &dataset_id, &run_id, &args.run)?;

    let tv_raw = read_ohlcv_csv(&args.tv_raw, tick_spec)?;
    let schedule = read_roll_schedule(&args.tv_rolls)?;
    let contract_bars = load_contract_maps(&args.databento, tick_spec, timeframe)?;
    let (contract_map, mut report) =
        select_contracts_by_tv_match(&schedule, &tv_raw, &contract_bars);
    let parity = compare_tv_to_contracts(
        &tv_raw,
        &contract_map,
        &contract_bars,
        args.allow_price_mismatches,
        args.allow_volume_mismatches,
        args.require_full_tv_coverage,
        &mut report,
    );

    write_json_atomic(&paths.artifact_dir.join("contract_map.json"), &contract_map)?;
    write_json_atomic(&paths.artifact_dir.join("raw_parity_report.json"), &parity)?;
    write_json_atomic(&paths.artifact_dir.join("validation_report.json"), &report)?;

    let mut manifest = DataManifest::new(
        "validate-raw",
        &dataset_id,
        &run_id,
        command.created_at,
        report.status,
    );
    manifest.sources.push(fingerprint_file(&args.tv_raw)?);
    manifest.sources.push(fingerprint_file(&args.tv_rolls)?);
    manifest.sources.push(fingerprint_path(&args.databento)?);
    manifest.outputs.extend([
        "contract_map.json".to_string(),
        "raw_parity_report.json".to_string(),
        "validation_report.json".to_string(),
    ]);

    finish_run(
        &paths,
        &command,
        report.status,
        manifest,
        &report,
        "Databento Raw Parity",
        vec![
            format!("overlap rows: {}", parity.overlap_rows),
            format!("price mismatch rows: {}", parity.price_mismatch_rows),
            format!(
                "volume-only mismatch rows: {}",
                parity.volume_only_mismatch_rows
            ),
            format!("missing Databento rows: {}", parity.missing_databento_rows),
        ],
    )?;
    ensure_not_fail(report.status)
}

fn run_backadjust_databento(args: BackadjustDatabentoArgs) -> Result<()> {
    let tick_spec = TickSpec::parse(&args.run.tick_size)?;
    let timeframe = Timeframe::parse(&args.timeframe)?;
    let dataset_id = args
        .run
        .dataset_id
        .clone()
        .unwrap_or_else(|| dataset_id_from_path(&args.output));
    let run_id = args
        .run
        .run_id
        .clone()
        .unwrap_or_else(|| default_run_id("backadjust_databento"));
    let (paths, command) = start_run("backadjust-databento", &dataset_id, &run_id, &args.run)?;

    if args.tv_backadjusted_parity.is_some() && args.tv_backadjusted_tail.is_some() {
        return Err(anyhow!(
            "--tv-backadjusted-parity and --tv-backadjusted-tail are mutually exclusive"
        ));
    }
    if args.output.exists() && !args.force {
        return Err(anyhow!(
            "{} already exists. Pass --force to replace it.",
            args.output.display()
        ));
    }

    let schedule = read_roll_schedule(&args.tv_rolls)?;
    let contract_bars = load_contract_maps(&args.databento, tick_spec, timeframe)?;
    let contract_map = if let Some(path) = args.contract_map.as_ref() {
        read_contract_map(path)?
    } else {
        select_contracts_by_coverage(&schedule, &contract_bars)
    };
    let mut result = backadjust_from_contracts(&schedule, &contract_map, &contract_bars)?;
    if args.contract_map.is_none() {
        result.report.push(ValidationFinding::warning(
            "coverage-inferred-contract-map",
            "contract map was inferred by coverage; validate against TV raw before production use",
        ));
    }

    let output_bars = result.bars;
    let mut mode_lines = Vec::new();
    let mut mode_outputs = Vec::new();
    let mut tv_backadjusted_source = None;
    let mut hybrid_validation_path = None;
    let mut hybrid_write_summary = None;
    if let Some(path) = args.tv_backadjusted_parity.as_ref() {
        let tv_backadjusted = read_ohlcv_csv(path, tick_spec)?;
        let parity = validate_tv_backadjusted_parity(
            &output_bars,
            &tv_backadjusted,
            args.allow_prefix_price_mismatches,
            args.allow_prefix_volume_mismatches,
        );
        for finding in parity.report.findings.iter().cloned() {
            result.report.push(finding);
        }
        write_json_atomic(
            &paths.artifact_dir.join("tv_parity_summary.json"),
            &parity.summary,
        )?;
        write_json_atomic(
            &paths.artifact_dir.join("tv_parity_report.json"),
            &parity.report,
        )?;
        let mismatch_details =
            collect_ohlcv_mismatch_details(&output_bars, &tv_backadjusted, None, tick_spec);
        write_ohlcv_mismatch_details_csv(
            &paths.artifact_dir.join("tv_parity_mismatch_details.csv"),
            &mismatch_details,
        )?;
        mode_lines.extend([
            "mode: Databento-authored TradingView parity".to_string(),
            format!("TradingView overlap rows: {}", parity.summary.overlap_rows),
            format!(
                "TradingView price mismatch rows: {}",
                parity.summary.price_mismatch_rows
            ),
            format!(
                "TradingView volume-only mismatch rows: {}",
                parity.summary.volume_only_mismatch_rows
            ),
            "output source: Databento candidate rows".to_string(),
        ]);
        mode_outputs.extend([
            "tv_parity_summary.json".to_string(),
            "tv_parity_report.json".to_string(),
            "tv_parity_mismatch_details.csv".to_string(),
        ]);
        tv_backadjusted_source = Some(path.clone());
    } else if let Some(path) = args.tv_backadjusted_tail.as_ref() {
        let candidate_artifact = paths.artifact_dir.join("databento_candidate.csv");
        write_ohlcv_csv(&candidate_artifact, &output_bars, tick_spec)?;
        let validation = validate_hybrid_tail_files(
            candidate_artifact.clone(),
            path.clone(),
            tick_spec,
            args.allow_prefix_price_mismatches,
            args.allow_prefix_volume_mismatches,
        )?;
        for finding in validation.report.findings.iter().cloned() {
            result.report.push(finding);
        }
        write_json_atomic(
            &paths.artifact_dir.join("hybrid_tail_validation.json"),
            &validation,
        )?;
        write_json_atomic(
            &paths.artifact_dir.join("hybrid_tail_plan.json"),
            &validation.plan,
        )?;
        write_json_atomic(
            &paths.artifact_dir.join("row_source_ranges.json"),
            &validation.plan.row_source_ranges,
        )?;
        let tv_backadjusted = read_ohlcv_csv(path, tick_spec)?;
        let mismatch_details = collect_ohlcv_mismatch_details(
            &output_bars,
            &tv_backadjusted,
            validation.plan.boundary_timestamp,
            tick_spec,
        );
        write_ohlcv_mismatch_details_csv(
            &paths.artifact_dir.join("hybrid_tail_mismatch_details.csv"),
            &mismatch_details,
        )?;
        mode_lines.push("mode: Databento-prefix and TradingView-tail".to_string());
        mode_lines.extend(hybrid_summary_lines(&validation));
        mode_outputs.extend([
            "databento_candidate.csv".to_string(),
            "hybrid_tail_validation.json".to_string(),
            "hybrid_tail_plan.json".to_string(),
            "row_source_ranges.json".to_string(),
            "hybrid_tail_mismatch_details.csv".to_string(),
        ]);
        tv_backadjusted_source = Some(path.clone());
        hybrid_validation_path = Some(paths.artifact_dir.join("hybrid_tail_validation.json"));
    }

    let output_written = result.report.status != ValidationStatus::Fail;
    if output_written {
        if let Some(validation_path) = hybrid_validation_path.as_ref() {
            let raw = std::fs::read_to_string(validation_path)
                .with_context(|| format!("failed to read {}", validation_path.display()))?;
            let validation: HybridTailValidation = serde_json::from_str(&raw)
                .with_context(|| format!("failed to parse {}", validation_path.display()))?;
            let summary =
                write_hybrid_tail_output(&validation, &args.output, args.force, tick_spec)?;
            write_json_atomic(
                &paths.artifact_dir.join("hybrid_tail_write_summary.json"),
                &summary,
            )?;
            hybrid_write_summary = Some(summary);
            mode_outputs.push("hybrid_tail_write_summary.json".to_string());
        } else {
            write_ohlcv_csv(&args.output, &output_bars, tick_spec)?;
        }
    }
    write_json_atomic(&paths.artifact_dir.join("contract_map.json"), &contract_map)?;
    write_json_atomic(
        &paths.artifact_dir.join("backadjust_report.json"),
        &result.report,
    )?;
    write_json_atomic(
        &paths.artifact_dir.join("validation_report.json"),
        &result.report,
    )?;

    let mut manifest = DataManifest::new(
        "backadjust-databento",
        &dataset_id,
        &run_id,
        command.created_at,
        result.report.status,
    );
    manifest.sources.push(fingerprint_file(&args.tv_rolls)?);
    if let Some(path) = args.contract_map.as_ref() {
        manifest.sources.push(fingerprint_file(path)?);
    } else {
        manifest.notes.push(
            "contract map inferred by coverage; validate against TV raw before production use"
                .to_string(),
        );
    }
    if let Some(path) = tv_backadjusted_source.as_ref() {
        manifest.sources.push(fingerprint_file(path)?);
        if args.tv_backadjusted_tail.is_some() {
            manifest.source_authority = Some("databento-prefix-with-tradingview-tail".to_string());
            manifest.mismatch_policy = Some(format!(
                "allow-prefix-price-mismatches={}, allow-prefix-volume-mismatches={}",
                args.allow_prefix_price_mismatches, args.allow_prefix_volume_mismatches
            ));
        } else {
            manifest.source_authority = Some("databento-authored-tv-like-parity".to_string());
            manifest.mismatch_policy = Some(format!(
                "allow-price-mismatches={}, allow-volume-mismatches={}",
                args.allow_prefix_price_mismatches, args.allow_prefix_volume_mismatches
            ));
        }
    } else {
        manifest.source_authority = Some("databento-only".to_string());
        manifest.mismatch_policy = Some("strict".to_string());
    }
    manifest.sources.push(fingerprint_path(&args.databento)?);
    manifest.add_row_count("databento_candidate", output_bars.len());
    manifest.add_timestamp_range(
        "databento_candidate",
        output_bars.first().map(|bar| bar.timestamp),
        output_bars.last().map(|bar| bar.timestamp),
    );
    if let Some(summary) = hybrid_write_summary.as_ref() {
        manifest.add_row_count("output", summary.output_rows);
        manifest.add_row_count("databento_prefix", summary.databento_prefix_rows);
        manifest.add_row_count("tradingview_tail", summary.tv_tail_rows);
        manifest.add_timestamp_range(
            "output",
            summary
                .row_source_ranges
                .first()
                .and_then(|range| range.first_timestamp),
            summary
                .row_source_ranges
                .last()
                .and_then(|range| range.last_timestamp),
        );
    }
    if output_written {
        manifest.outputs.push(path_for_json(&args.output));
    }
    manifest.outputs.extend([
        "contract_map.json".to_string(),
        "backadjust_report.json".to_string(),
        "validation_report.json".to_string(),
    ]);
    manifest.outputs.extend(mode_outputs);

    let mut extra_lines = if output_written {
        vec![
            format!("output: `{}`", path_for_json(&args.output)),
            format!(
                "rows prepared from Databento before final mode write: {}",
                output_bars.len()
            ),
        ]
    } else {
        vec![
            "output not written because validation failed".to_string(),
            format!("rows prepared before rejection: {}", output_bars.len()),
        ]
    };
    extra_lines.extend(mode_lines);
    finish_run(
        &paths,
        &command,
        result.report.status,
        manifest,
        &result.report,
        "Databento Backadjustment",
        extra_lines,
    )?;
    ensure_not_fail(result.report.status)
}

fn run_stitch_validate(args: StitchValidateArgs) -> Result<()> {
    let tick_spec = TickSpec::parse(&args.run.tick_size)?;
    let dataset_id = args
        .run
        .dataset_id
        .clone()
        .unwrap_or_else(|| dataset_id_from_path(&args.incoming));
    let run_id = args
        .run
        .run_id
        .clone()
        .unwrap_or_else(|| default_run_id("stitch_validate"));
    let (paths, command) = start_run("stitch validate", &dataset_id, &run_id, &args.run)?;

    let base_hash = fingerprint_file(&args.base)?;
    let incoming_hash = fingerprint_file(&args.incoming)?;
    let base = read_ohlcv_csv(&args.base, tick_spec)?;
    let incoming = read_ohlcv_csv(&args.incoming, tick_spec)?;
    let validation = validate_stitch(
        args.base.clone(),
        base_hash.sha256.clone(),
        &base,
        args.incoming.clone(),
        incoming_hash.sha256.clone(),
        &incoming,
    );

    write_json_atomic(
        &paths.artifact_dir.join("stitch_validation_report.json"),
        &validation,
    )?;
    write_json_atomic(
        &paths.artifact_dir.join("stitch_plan.json"),
        &validation.plan,
    )?;
    write_json_atomic(
        &paths.artifact_dir.join("validation_report.json"),
        &validation.report,
    )?;

    let mut manifest = DataManifest::new(
        "stitch validate",
        &dataset_id,
        &run_id,
        command.created_at,
        validation.status,
    );
    manifest.sources.push(base_hash);
    manifest.sources.push(incoming_hash);
    manifest.outputs.extend([
        "stitch_validation_report.json".to_string(),
        "stitch_plan.json".to_string(),
        "validation_report.json".to_string(),
    ]);

    finish_run(
        &paths,
        &command,
        validation.status,
        manifest,
        &validation.report,
        "Stitch Validation",
        vec![
            format!("overlap rows: {}", validation.plan.overlap_rows),
            format!("extension rows: {}", validation.plan.extension_rows),
            format!("output rows: {}", validation.plan.output_rows),
        ],
    )?;
    ensure_not_fail(validation.status)
}

fn run_stitch_write(args: StitchWriteArgs) -> Result<()> {
    let tick_spec = TickSpec::parse(&args.run.tick_size)?;
    let raw = std::fs::read_to_string(&args.validation_report)
        .with_context(|| format!("failed to read {}", args.validation_report.display()))?;
    let validation: StitchValidation = serde_json::from_str(&raw)
        .with_context(|| format!("failed to parse {}", args.validation_report.display()))?;

    let dataset_id = args
        .run
        .dataset_id
        .clone()
        .unwrap_or_else(|| dataset_id_from_path(&args.output));
    let run_id = args
        .run
        .run_id
        .clone()
        .unwrap_or_else(|| default_run_id("stitch_write"));
    let (paths, command) = start_run("stitch write", &dataset_id, &run_id, &args.run)?;

    if !validation.status.is_pass() {
        return Err(anyhow!(
            "{} status is not pass; refusing to write",
            args.validation_report.display()
        ));
    }
    if args.output.exists() && !args.force {
        return Err(anyhow!(
            "{} already exists. Pass --force to replace it.",
            args.output.display()
        ));
    }

    let base_fingerprint = fingerprint_file(&validation.plan.base.path)?;
    let incoming_fingerprint = fingerprint_file(&validation.plan.incoming.path)?;
    if base_fingerprint.sha256 != validation.plan.base.sha256 {
        return Err(anyhow!("base source hash changed since validation"));
    }
    if incoming_fingerprint.sha256 != validation.plan.incoming.sha256 {
        return Err(anyhow!("incoming source hash changed since validation"));
    }

    let base = read_ohlcv_csv(&validation.plan.base.path, tick_spec)?;
    let incoming = read_ohlcv_csv(&validation.plan.incoming.path, tick_spec)?;
    let output = stitch_bars(&validation, &base, &incoming)?;
    write_ohlcv_csv(&args.output, &output, tick_spec)?;

    let mut report = ValidationReport::new(
        "stitch write",
        format!(
            "stitched {} rows into {}",
            output.len(),
            args.output.display()
        ),
    );
    report.status = ValidationStatus::Pass;

    let mut manifest = DataManifest::new(
        "stitch write",
        &dataset_id,
        &run_id,
        command.created_at,
        report.status,
    );
    manifest
        .sources
        .push(fingerprint_file(&args.validation_report)?);
    manifest.sources.push(base_fingerprint);
    manifest.sources.push(incoming_fingerprint);
    manifest.outputs.push(path_for_json(&args.output));

    write_json_atomic(&paths.artifact_dir.join("validation_report.json"), &report)?;
    finish_run(
        &paths,
        &command,
        report.status,
        manifest,
        &report,
        "Stitch Write",
        vec![
            format!("output: `{}`", path_for_json(&args.output)),
            format!("rows written: {}", output.len()),
        ],
    )?;
    Ok(())
}

fn run_tv_extend_validate(args: TvExtendValidateArgs) -> Result<()> {
    let tick_spec = TickSpec::parse(&args.run.tick_size)?;
    let dataset_id = args
        .run
        .dataset_id
        .clone()
        .unwrap_or_else(|| dataset_id_from_path(&args.incoming_tv_backadjusted));
    let run_id = args
        .run
        .run_id
        .clone()
        .unwrap_or_else(|| default_run_id("tv_extend_validate"));
    let (paths, command) = start_run("tv-extend validate", &dataset_id, &run_id, &args.run)?;

    let validation = validate_tv_extension(
        args.base.clone(),
        args.incoming_tv_backadjusted.clone(),
        tick_spec,
    )?;
    write_json_atomic(
        &paths.artifact_dir.join("tv_extension_validation.json"),
        &validation,
    )?;
    write_json_atomic(
        &paths.artifact_dir.join("tv_extension_plan.json"),
        &validation.plan,
    )?;
    write_json_atomic(
        &paths.artifact_dir.join("validation_report.json"),
        &validation.report,
    )?;

    let mut manifest = DataManifest::new(
        "tv-extend validate",
        &dataset_id,
        &run_id,
        command.created_at,
        validation.status,
    );
    manifest.sources.push(fingerprint_file(&args.base)?);
    manifest
        .sources
        .push(fingerprint_file(&args.incoming_tv_backadjusted)?);
    manifest.outputs.extend([
        "tv_extension_validation.json".to_string(),
        "tv_extension_plan.json".to_string(),
        "validation_report.json".to_string(),
    ]);

    finish_run(
        &paths,
        &command,
        validation.status,
        manifest,
        &validation.report,
        "TradingView Extension Validation",
        vec![
            format!("overlap rows: {}", validation.plan.overlap_rows),
            format!("append rows: {}", validation.plan.append_rows),
            format!("output rows: {}", validation.plan.output_rows),
        ],
    )?;
    ensure_not_fail(validation.status)
}

fn run_tv_extend_write(args: TvExtendWriteArgs) -> Result<()> {
    let raw = std::fs::read_to_string(&args.validation_report)
        .with_context(|| format!("failed to read {}", args.validation_report.display()))?;
    let validation: TvExtensionValidation = serde_json::from_str(&raw)
        .with_context(|| format!("failed to parse {}", args.validation_report.display()))?;

    let dataset_id = args
        .run
        .dataset_id
        .clone()
        .unwrap_or_else(|| dataset_id_from_path(&args.output));
    let run_id = args
        .run
        .run_id
        .clone()
        .unwrap_or_else(|| default_run_id("tv_extend_write"));
    let (paths, command) = start_run("tv-extend write", &dataset_id, &run_id, &args.run)?;

    let write_summary = write_tv_extension_output(&validation, &args.output, args.force)?;
    let mut report = ValidationReport::new(
        "tv-extend write",
        format!(
            "extended {} with {} TradingView rows",
            args.output.display(),
            write_summary.append_rows
        ),
    );
    report.status = ValidationStatus::Pass;

    write_json_atomic(
        &paths.artifact_dir.join("tv_extension_write_summary.json"),
        &write_summary,
    )?;
    write_json_atomic(&paths.artifact_dir.join("validation_report.json"), &report)?;

    let mut manifest = DataManifest::new(
        "tv-extend write",
        &dataset_id,
        &run_id,
        command.created_at,
        report.status,
    );
    manifest
        .sources
        .push(fingerprint_file(&args.validation_report)?);
    manifest
        .sources
        .push(fingerprint_file(&validation.plan.base.path)?);
    manifest
        .sources
        .push(fingerprint_file(&validation.plan.incoming.path)?);
    manifest.outputs.extend([
        path_for_json(&args.output),
        "tv_extension_write_summary.json".to_string(),
        "validation_report.json".to_string(),
    ]);
    manifest.notes.push(
        "base file bytes are copied as the exact output prefix; appended rows are copied from the incoming TradingView backadjusted CSV"
            .to_string(),
    );

    finish_run(
        &paths,
        &command,
        report.status,
        manifest,
        &report,
        "TradingView Extension Write",
        vec![
            format!("output: `{}`", path_for_json(&args.output)),
            format!("base prefix bytes: {}", write_summary.base_prefix_bytes),
            format!("append rows: {}", write_summary.append_rows),
            format!("base prefix matches: {}", write_summary.base_prefix_matches),
        ],
    )?;
    Ok(())
}

fn run_hybrid_tail_validate(args: HybridTailValidateArgs) -> Result<()> {
    let tick_spec = TickSpec::parse(&args.run.tick_size)?;
    let dataset_id = args
        .run
        .dataset_id
        .clone()
        .unwrap_or_else(|| dataset_id_from_path(&args.databento_candidate));
    let run_id = args
        .run
        .run_id
        .clone()
        .unwrap_or_else(|| default_run_id("hybrid_tail_validate"));
    let (paths, command) = start_run("hybrid-tv-tail validate", &dataset_id, &run_id, &args.run)?;

    let validation = validate_hybrid_tail_files(
        args.databento_candidate.clone(),
        args.tv_backadjusted.clone(),
        tick_spec,
        args.allow_prefix_price_mismatches,
        args.allow_prefix_volume_mismatches,
    )?;
    write_json_atomic(
        &paths.artifact_dir.join("hybrid_tail_validation.json"),
        &validation,
    )?;
    write_json_atomic(
        &paths.artifact_dir.join("hybrid_tail_plan.json"),
        &validation.plan,
    )?;
    write_json_atomic(
        &paths.artifact_dir.join("row_source_ranges.json"),
        &validation.plan.row_source_ranges,
    )?;
    let candidate_bars = read_ohlcv_csv(&args.databento_candidate, tick_spec)?;
    let tv_backadjusted_bars = read_ohlcv_csv(&args.tv_backadjusted, tick_spec)?;
    let mismatch_details = collect_ohlcv_mismatch_details(
        &candidate_bars,
        &tv_backadjusted_bars,
        validation.plan.boundary_timestamp,
        tick_spec,
    );
    write_ohlcv_mismatch_details_csv(
        &paths.artifact_dir.join("hybrid_tail_mismatch_details.csv"),
        &mismatch_details,
    )?;
    write_json_atomic(
        &paths.artifact_dir.join("validation_report.json"),
        &validation.report,
    )?;

    let mut manifest = DataManifest::new(
        "hybrid-tv-tail validate",
        &dataset_id,
        &run_id,
        command.created_at,
        validation.status,
    );
    manifest
        .sources
        .push(fingerprint_file(&args.databento_candidate)?);
    manifest
        .sources
        .push(fingerprint_file(&args.tv_backadjusted)?);
    manifest.source_authority = Some("databento-prefix-with-tradingview-tail".to_string());
    manifest.mismatch_policy = Some(format!(
        "allow-prefix-price-mismatches={}, allow-prefix-volume-mismatches={}",
        args.allow_prefix_price_mismatches, args.allow_prefix_volume_mismatches
    ));
    manifest.add_row_count("databento_prefix", validation.plan.databento_prefix_rows);
    manifest.add_row_count("tradingview_tail", validation.plan.tv_tail_rows);
    manifest.outputs.extend([
        "hybrid_tail_validation.json".to_string(),
        "hybrid_tail_plan.json".to_string(),
        "row_source_ranges.json".to_string(),
        "hybrid_tail_mismatch_details.csv".to_string(),
        "validation_report.json".to_string(),
    ]);

    finish_run(
        &paths,
        &command,
        validation.status,
        manifest,
        &validation.report,
        "Hybrid Tail Validation",
        hybrid_summary_lines(&validation),
    )?;
    ensure_not_fail(validation.status)
}

fn run_hybrid_tail_write(args: HybridTailWriteArgs) -> Result<()> {
    let tick_spec = TickSpec::parse(&args.run.tick_size)?;
    let raw = std::fs::read_to_string(&args.validation_report)
        .with_context(|| format!("failed to read {}", args.validation_report.display()))?;
    let validation: HybridTailValidation = serde_json::from_str(&raw)
        .with_context(|| format!("failed to parse {}", args.validation_report.display()))?;

    let dataset_id = args
        .run
        .dataset_id
        .clone()
        .unwrap_or_else(|| dataset_id_from_path(&args.output));
    let run_id = args
        .run
        .run_id
        .clone()
        .unwrap_or_else(|| default_run_id("hybrid_tail_write"));
    let (paths, command) = start_run("hybrid-tv-tail write", &dataset_id, &run_id, &args.run)?;

    let write_summary = write_hybrid_tail_output(&validation, &args.output, args.force, tick_spec)?;
    let mut report = ValidationReport::new(
        "hybrid-tv-tail write",
        format!(
            "wrote {} hybrid rows into {}",
            write_summary.output_rows,
            args.output.display()
        ),
    );
    report.status = ValidationStatus::Pass;

    write_json_atomic(
        &paths.artifact_dir.join("hybrid_tail_write_summary.json"),
        &write_summary,
    )?;
    write_json_atomic(&paths.artifact_dir.join("validation_report.json"), &report)?;

    let mut manifest = DataManifest::new(
        "hybrid-tv-tail write",
        &dataset_id,
        &run_id,
        command.created_at,
        report.status,
    );
    manifest
        .sources
        .push(fingerprint_file(&args.validation_report)?);
    manifest
        .sources
        .push(fingerprint_file(&validation.plan.databento_candidate.path)?);
    manifest
        .sources
        .push(fingerprint_file(&validation.plan.tv_backadjusted.path)?);
    manifest.outputs.extend([
        path_for_json(&args.output),
        "hybrid_tail_write_summary.json".to_string(),
        "validation_report.json".to_string(),
    ]);
    manifest.source_authority = Some("databento-prefix-with-tradingview-tail".to_string());
    manifest.mismatch_policy = Some(format!(
        "allow-prefix-price-mismatches={}, allow-prefix-volume-mismatches={}",
        validation.plan.mismatch_policy.allowed_price_mismatch_rows,
        validation
            .plan
            .mismatch_policy
            .allowed_volume_only_mismatch_rows
    ));
    manifest.add_row_count("output", write_summary.output_rows);
    manifest.add_row_count("databento_prefix", write_summary.databento_prefix_rows);
    manifest.add_row_count("tradingview_tail", write_summary.tv_tail_rows);

    finish_run(
        &paths,
        &command,
        report.status,
        manifest,
        &report,
        "Hybrid Tail Write",
        vec![
            format!("output: `{}`", path_for_json(&args.output)),
            format!("boundary: `{:?}`", write_summary.boundary_timestamp),
            format!(
                "Databento prefix rows: {}",
                write_summary.databento_prefix_rows
            ),
            format!("TradingView tail rows: {}", write_summary.tv_tail_rows),
        ],
    )?;
    Ok(())
}

fn start_run(
    command: &str,
    dataset_id: &str,
    run_id: &str,
    run_args: &RunArgs,
) -> Result<(DataRunPaths, CommandRecord)> {
    let paths = data_run_paths(
        &run_args.runs_root,
        &run_args.registry_dir,
        dataset_id,
        run_id,
    );
    let argv = std::env::args().collect::<Vec<_>>();
    let command = prepare_start_files(
        &paths,
        command,
        dataset_id,
        run_id,
        run_args.force_run,
        &argv,
    )?;
    Ok((paths, command))
}

fn finish_run(
    paths: &DataRunPaths,
    command: &CommandRecord,
    status: ValidationStatus,
    manifest: DataManifest,
    report: &ValidationReport,
    title: &str,
    extra_lines: Vec<String>,
) -> Result<()> {
    write_json_atomic(&paths.artifact_dir.join("manifest.json"), &manifest)?;
    write_text_atomic(
        &paths.reports_dir.join("summary.md"),
        &summary_markdown(title, report, &extra_lines),
    )?;
    write_checksums(paths)?;
    write_registry_record(paths, command, status)
}

fn ensure_not_fail(status: ValidationStatus) -> Result<()> {
    if status != ValidationStatus::Fail {
        Ok(())
    } else {
        Err(anyhow!(
            "validation status is {status:?}; see the run report"
        ))
    }
}

fn load_contract_maps(
    databento: &Path,
    tick_spec: TickSpec,
    timeframe: Timeframe,
) -> Result<HashMap<String, BarMap>> {
    if is_dbn_path(databento) {
        let by_symbol = read_ohlcv_by_symbol(databento, tick_spec)?;
        let mut resampled = Vec::with_capacity(by_symbol.len());
        for (symbol, bars) in by_symbol {
            tracing::info!(contract = %symbol, path = %databento.display(), "resampling DBN contract");
            resampled.push((symbol, resample_bars(&bars, timeframe)?));
        }
        return Ok(maps_from_resampled(resampled));
    }

    let contracts = discover_contract_csvs(databento)?;
    let mut resampled = Vec::with_capacity(contracts.len());
    for contract in contracts {
        tracing::info!(contract = %contract.symbol, path = %contract.path.display(), "resampling contract");
        let bars = resample_csv(&contract.path, tick_spec, timeframe)
            .with_context(|| format!("failed to resample {}", contract.path.display()))?;
        resampled.push((contract.symbol, bars));
    }
    Ok(maps_from_resampled(resampled))
}

#[derive(Debug, Clone, Serialize)]
struct RawParitySummary {
    overlap_rows: usize,
    exact_ohlcv_rows: usize,
    price_mismatch_rows: usize,
    volume_only_mismatch_rows: usize,
    missing_databento_rows: usize,
    selected_segments: Vec<crate::contract::SegmentContract>,
}

fn compare_tv_to_contracts(
    tv_raw: &[OhlcvBar],
    contract_map: &ContractMap,
    contract_bars: &HashMap<String, BarMap>,
    allow_price_mismatches: usize,
    allow_volume_mismatches: usize,
    require_full_tv_coverage: bool,
    report: &mut ValidationReport,
) -> RawParitySummary {
    let mut overlap_rows = 0;
    let mut exact_ohlcv_rows = 0;
    let mut price_mismatch_rows = 0;
    let mut volume_only_mismatch_rows = 0;
    let mut missing_databento_rows = 0;
    let mut detailed_findings = 0;

    for segment in &contract_map.segments {
        let Some(bars) = contract_bars.get(&segment.contract) else {
            report.push(ValidationFinding::error(
                "selected-contract-missing",
                format!("selected contract {} was not loaded", segment.contract),
            ));
            continue;
        };
        for tv_bar in tv_raw
            .iter()
            .filter(|bar| bar.timestamp >= segment.start && bar.timestamp <= segment.end)
        {
            let Some(databento_bar) = bars.get(&tv_bar.timestamp) else {
                missing_databento_rows += 1;
                continue;
            };
            overlap_rows += 1;
            if databento_bar.same_ohlc(tv_bar) && databento_bar.volume == tv_bar.volume {
                exact_ohlcv_rows += 1;
            } else if !databento_bar.same_ohlc(tv_bar) {
                price_mismatch_rows += 1;
                if detailed_findings < 25 {
                    detailed_findings += 1;
                    report.push(
                        ValidationFinding::warning(
                            "price-mismatch",
                            format!("{} differs from TV raw", segment.contract),
                        )
                        .at(tv_bar.timestamp),
                    );
                }
            } else {
                volume_only_mismatch_rows += 1;
                if detailed_findings < 25 {
                    detailed_findings += 1;
                    report.push(
                        ValidationFinding::warning(
                            "volume-only-mismatch",
                            format!("{} volume differs from TV raw", segment.contract),
                        )
                        .at(tv_bar.timestamp),
                    );
                }
            }
        }
    }

    report.fail_if(
        overlap_rows == 0,
        "no-overlap",
        "no TV/Databento overlap rows were found",
    );
    report.fail_if(
        price_mismatch_rows > allow_price_mismatches,
        "price-mismatch-budget-exceeded",
        format!(
            "{price_mismatch_rows} price mismatch rows exceed allowed budget {allow_price_mismatches}"
        ),
    );
    report.fail_if(
        volume_only_mismatch_rows > allow_volume_mismatches,
        "volume-mismatch-budget-exceeded",
        format!(
            "{volume_only_mismatch_rows} volume-only mismatch rows exceed allowed budget {allow_volume_mismatches}"
        ),
    );
    if require_full_tv_coverage {
        report.fail_if(
            missing_databento_rows > 0,
            "missing-databento-coverage",
            format!("{missing_databento_rows} TV rows have no Databento overlap"),
        );
    } else {
        report.warn_if(
            missing_databento_rows > 0,
            "partial-databento-coverage",
            format!("{missing_databento_rows} TV rows were outside Databento coverage"),
        );
    }

    RawParitySummary {
        overlap_rows,
        exact_ohlcv_rows,
        price_mismatch_rows,
        volume_only_mismatch_rows,
        missing_databento_rows,
        selected_segments: contract_map.segments.clone(),
    }
}

fn write_rolls_csv(path: &Path, schedule: &RollSchedule) -> Result<()> {
    let mut writer = csv::Writer::from_path(path)?;
    writer.write_record(["index", "start", "end", "delta_ticks", "contract"])?;
    for segment in &schedule.segments {
        writer.write_record([
            segment.index.to_string(),
            segment.start.to_rfc3339(),
            segment.end.to_rfc3339(),
            segment.delta_ticks.to_string(),
            segment.contract.clone().unwrap_or_default(),
        ])?;
    }
    writer.flush()?;
    Ok(())
}
