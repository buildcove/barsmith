use std::fs;
use std::path::Path;

use anyhow::Result;
use barsmith_core::{Config, Direction, ReportMetricsMode};
use barsmith_targets::features::FeatureCatalog;
use barsmith_targets::{
    PrepareDatasetOptions, TargetFrame, TargetMetadata, TargetRegistry,
    prepare_dataset_with_options_and_registry,
};
use polars::prelude::*;
use polars_io::prelude::CsvReadOptions;
use tempfile::tempdir;

const EXTENSION_TARGET_ID: &str = "extension_probe";
const EXTENSION_FEATURE_RANGES: &str = r#"
{
  "close": {
    "min": "auto",
    "max": "auto",
    "increment": "auto",
    "operators": [">"],
    "description": "Smoke-test close threshold for extension registries"
  },
  "extension_probe": {
    "min": 0,
    "max": 1,
    "increment": 1,
    "operators": [">"],
    "description": "Target output that must never enter the feature catalog"
  },
  "rr_extension_probe": {
    "min": -1,
    "max": 1,
    "increment": 1,
    "operators": [">"],
    "description": "RR output that must never enter the feature catalog"
  }
}
"#;

static EXTENSION_TARGETS: [TargetMetadata; 1] = [TargetMetadata::new(
    EXTENSION_TARGET_ID,
    true,
    None,
    EXTENSION_FEATURE_RANGES,
    attach_extension_probe,
)];

fn extension_registry() -> TargetRegistry {
    TargetRegistry::new(&EXTENSION_TARGETS, EXTENSION_TARGET_ID)
}

fn attach_extension_probe(frame: &mut TargetFrame<'_>, config: &Config) -> Result<()> {
    let close = frame.column_with_nans("close")?;
    let len = close.len();
    let long: Vec<bool> = close.iter().map(|value| value.is_finite()).collect();
    let short = vec![false; len];
    let rr_long = vec![1.0; len];
    let rr_short = vec![-1.0; len];
    let exit_i_long: Vec<Option<usize>> = (0..len)
        .map(|idx| (idx + 1 < len).then_some(idx + 1))
        .collect();
    let exit_i_short = vec![None; len];

    frame.write_basic_target(
        EXTENSION_TARGET_ID,
        config.direction,
        (long, short, rr_long, rr_short, exit_i_long, exit_i_short),
    )
}

fn make_config(csv_path: &Path, output_dir: &Path) -> Config {
    Config {
        input_csv: csv_path.to_path_buf(),
        source_csv: Some(csv_path.to_path_buf()),
        direction: Direction::Long,
        target: EXTENSION_TARGET_ID.to_string(),
        output_dir: output_dir.to_path_buf(),
        max_depth: 1,
        min_sample_size: 1,
        min_sample_size_report: 1,
        include_date_start: None,
        include_date_end: None,
        batch_size: 16,
        n_workers: 1,
        auto_batch: false,
        resume_offset: 0,
        explicit_resume_offset: false,
        max_combos: None,
        dry_run: false,
        quiet: true,
        report_metrics: ReportMetricsMode::Off,
        report_top: 5,
        force_recompute: true,
        max_drawdown: 50.0,
        max_drawdown_report: None,
        min_calmar_report: None,
        strict_min_pruning: true,
        enable_subset_pruning: false,
        enable_feature_pairs: false,
        feature_pairs_limit: None,
        catalog_hash: None,
        stats_detail: barsmith_core::config::StatsDetail::Full,
        eval_profile: barsmith_core::config::EvalProfileMode::Off,
        eval_profile_sample_rate: 1,
        s3_output: None,
        s3_upload_each_batch: false,
        capital_dollar: None,
        risk_pct_per_trade: None,
        equity_time_years: None,
        asset: None,
        risk_per_trade_dollar: None,
        cost_per_trade_dollar: None,
        cost_per_trade_r: None,
        dollars_per_r: None,
        tick_size: None,
        stacking_mode: barsmith_core::config::StackingMode::Stacking,
        position_sizing: barsmith_core::config::PositionSizingMode::Fractional,
        stop_distance_column: None,
        stop_distance_unit: barsmith_core::config::StopDistanceUnit::Points,
        min_contracts: 1,
        max_contracts: None,
        point_value: None,
        tick_value: None,
        margin_per_contract_dollar: None,
        require_any_features: Vec::new(),
    }
}

#[test]
fn custom_registry_can_prepare_and_catalog_an_extension_target() -> Result<()> {
    let temp_dir = tempdir()?;
    let csv_path = temp_dir.path().join("extension.csv");
    fs::write(
        &csv_path,
        "\
timestamp,open,high,low,close,volume
2024-01-01T00:00:00Z,100.0,101.0,99.5,100.5,1000
2024-01-01T00:30:00Z,100.5,102.0,100.0,101.5,1100
2024-01-01T01:00:00Z,101.5,102.5,101.0,102.0,1200
2024-01-01T01:30:00Z,102.0,103.0,101.5,102.5,1300
",
    )?;

    let config = make_config(&csv_path, &temp_dir.path().join("out"));
    let registry = extension_registry();
    let prepared = prepare_dataset_with_options_and_registry(
        &config,
        PrepareDatasetOptions {
            drop_nan_rows_in_core: false,
            ..Default::default()
        },
        registry,
    )?;

    let df = CsvReadOptions::default()
        .with_has_header(true)
        .try_into_reader_with_file_path(Some(prepared.clone()))?
        .finish()?;
    assert!(df.column(EXTENSION_TARGET_ID).is_ok());
    assert!(df.column("rr_extension_probe").is_ok());
    assert!(df.column("extension_probe_exit_i").is_ok());

    let catalog = FeatureCatalog::build_with_dataset_and_registry(&prepared, &config, registry)?;
    assert!(
        catalog
            .comparison_specs
            .keys()
            .all(|name| !name.contains(EXTENSION_TARGET_ID)),
        "extension target outputs must stay out of scalar feature predicates"
    );

    Ok(())
}
