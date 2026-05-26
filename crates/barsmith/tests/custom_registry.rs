use std::fs;
use std::path::Path;

use anyhow::Result;
use barsmith::{FeatureCatalog, PrepareDatasetOptions, prepare_dataset_with_options_and_registry};
use barsmith_core::{Config, Direction, ReportMetricsMode};
use barsmith_sdk::{
    FeatureBlock, FeatureFrame, TargetFeatureSpec, TargetFrame, TargetMetadata, TargetRegistry,
};
use polars::prelude::*;
use polars_io::prelude::CsvReadOptions;
use tempfile::tempdir;

const EXTENSION_TARGET_ID: &str = "extension_probe";
const EXTENSION_FEATURE_POLICY: &str = r#"
{
  "schema_version": 1,
  "kind": "barsmith_feature_policy",
  "target": "extension_probe",
  "features": {
    "user_large_gap_up": {
      "kind": "boolean",
      "description": "Custom boolean feature owned by the extension target"
    },
    "close": {
      "kind": "numeric",
      "description": "Smoke-test close threshold for extension registries",
      "search": { "min": 100.0, "max": 103.0, "increment": 1.0, "operators": [">"] }
    },
    "user_gap_from_prev_close_pct": {
      "kind": "numeric",
      "description": "Custom numeric feature owned by the extension target",
      "search": { "min": 0.0, "max": 0.02, "increment": 0.01, "operators": [">"] }
    },
    "extension_probe": {
      "kind": "numeric",
      "description": "Target output that must never enter the feature catalog",
      "search": { "min": 0, "max": 1, "increment": 1, "operators": [">"] }
    },
    "rr_extension_probe": {
      "kind": "numeric",
      "description": "RR output that must never enter the feature catalog",
      "search": { "min": -1, "max": 1, "increment": 1, "operators": [">"] }
    }
  }
}
"#;

const EXTENSION_FEATURE_SPEC: TargetFeatureSpec = TargetFeatureSpec::new(
    "extension boolean feature",
    "extension continuous feature",
    &["user_large_gap_up"],
    &["user_gap_from_prev_close_pct"],
    &["close"],
    &["user_gap_from_prev_close_pct"],
    &[],
);

const EXTENSION_FEATURE_BLOCKS: &[FeatureBlock] = &[FeatureBlock::new(
    "extension_gap_features",
    &["user_gap_from_prev_close_pct", "user_large_gap_up"],
    1,
    compute_extension_gap_features,
)];

static EXTENSION_TARGETS: [TargetMetadata; 1] = [TargetMetadata::new(
    EXTENSION_TARGET_ID,
    true,
    None,
    EXTENSION_FEATURE_POLICY,
    EXTENSION_FEATURE_SPEC,
    EXTENSION_FEATURE_BLOCKS,
    attach_extension_probe,
)];

fn extension_registry() -> TargetRegistry {
    TargetRegistry::new(&EXTENSION_TARGETS, Some(EXTENSION_TARGET_ID))
}

fn compute_extension_gap_features(frame: &mut FeatureFrame<'_>) -> Result<()> {
    let open = frame.f64_column("open")?;
    let close = frame.f64_column("close")?;
    let gap = gap_from_previous_close_pct(&open, &close);
    let large_gap_up = gap
        .iter()
        .map(|value| value.is_finite() && *value >= 0.0025)
        .collect();

    frame.add_numeric_feature("user_gap_from_prev_close_pct", gap)?;
    frame.add_boolean_feature("user_large_gap_up", large_gap_up)?;
    Ok(())
}

fn gap_from_previous_close_pct(open: &[f64], close: &[f64]) -> Vec<f64> {
    let len = open.len().min(close.len());
    let mut out = vec![0.0; len];
    for idx in 1..len {
        let previous_close = close[idx - 1];
        out[idx] = if open[idx].is_finite()
            && previous_close.is_finite()
            && previous_close.abs() >= f64::EPSILON
        {
            (open[idx] - previous_close) / previous_close
        } else {
            0.0
        };
    }
    out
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
        eval_device: barsmith_core::config::EvalDevice::Cpu,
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
2024-01-01T00:30:00Z,101.0,102.0,100.0,101.5,1100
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
    assert!(df.column("user_gap_from_prev_close_pct").is_ok());
    assert!(df.column("user_large_gap_up").is_ok());

    let catalog = FeatureCatalog::build_with_dataset_and_registry(&prepared, &config, registry)?;
    assert!(
        catalog
            .descriptors
            .iter()
            .any(|descriptor| descriptor.name == "user_large_gap_up"),
        "custom boolean features should enter the extension target catalog"
    );
    assert!(
        catalog
            .comparison_specs
            .keys()
            .any(|name| name.starts_with("user_gap_from_prev_close_pct")),
        "custom numeric features should enter the extension target catalog"
    );
    assert!(
        catalog
            .comparison_specs
            .keys()
            .all(|name| !name.contains(EXTENSION_TARGET_ID)),
        "extension target outputs must stay out of scalar feature predicates"
    );
    let descriptor_names: Vec<&str> = catalog
        .descriptors
        .iter()
        .map(|descriptor| descriptor.name.as_str())
        .collect();
    assert_eq!(
        descriptor_names,
        vec![
            "user_large_gap_up",
            "close>100.0",
            "close>101.0",
            "close>102.0",
            "user_gap_from_prev_close_pct>0.0",
            "user_gap_from_prev_close_pct>0.01",
        ],
        "custom target descriptor order must remain boolean, then scalar thresholds, with target outputs excluded"
    );

    Ok(())
}

#[test]
fn custom_registry_rejects_malformed_numeric_input() -> Result<()> {
    let temp_dir = tempdir()?;
    let csv_path = temp_dir.path().join("malformed.csv");
    fs::write(
        &csv_path,
        "\
timestamp,open,high,low,close,volume
2024-01-01T00:00:00Z,100.0,101.0,99.5,100.5,1000
2024-01-01T00:30:00Z,101.0,102.0,100.0,not-a-number,1100
2024-01-01T01:00:00Z,101.5,102.5,101.0,102.0,1200
",
    )?;

    let config = make_config(&csv_path, &temp_dir.path().join("out"));
    let err = prepare_dataset_with_options_and_registry(
        &config,
        PrepareDatasetOptions {
            drop_nan_rows_in_core: false,
            ..Default::default()
        },
        extension_registry(),
    )
    .expect_err("malformed OHLCV values must not be silently converted");

    let message = format!("{err:?}");
    assert!(
        message.contains("close") || message.contains("CSV") || message.contains("DataFrame"),
        "unexpected malformed CSV error: {message}"
    );

    Ok(())
}
