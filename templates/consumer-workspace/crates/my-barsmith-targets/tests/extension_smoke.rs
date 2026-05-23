use std::fs;

use anyhow::Result;
use barsmith_core::{Config, Direction, ReportMetricsMode};
use barsmith_sdk::target_kit::features::FeatureCatalog;
use barsmith_sdk::{PrepareDatasetOptions, prepare_dataset_with_options_and_registry};
use my_barsmith_targets::TARGET_REGISTRY;
use polars_io::SerReader;
use polars_io::prelude::CsvReadOptions;
use tempfile::tempdir;

#[test]
fn template_prepares_custom_features_without_framework_edits() -> Result<()> {
    let temp_dir = tempdir()?;
    let csv = temp_dir.path().join("sample.csv");
    fs::write(
        &csv,
        "\
timestamp,open,high,low,close,volume
2024-01-01T00:00:00Z,100.0,101.0,99.5,100.5,1000
2024-01-01T00:30:00Z,101.0,102.0,100.0,101.5,1100
2024-01-01T01:00:00Z,101.5,102.5,101.0,102.0,1200
",
    )?;
    let config = Config {
        input_csv: csv.clone(),
        source_csv: Some(csv),
        direction: Direction::Long,
        target: "my_target".to_string(),
        output_dir: temp_dir.path().join("out"),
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
    };

    let prepared = prepare_dataset_with_options_and_registry(
        &config,
        PrepareDatasetOptions {
            drop_nan_rows_in_core: false,
            ..Default::default()
        },
        TARGET_REGISTRY,
    )?;
    let df = CsvReadOptions::default()
        .with_has_header(true)
        .try_into_reader_with_file_path(Some(prepared.clone()))?
        .finish()?;

    assert!(df.column("user_gap_from_prev_close_pct").is_ok());
    assert!(df.column("user_large_gap_up").is_ok());
    assert!(df.column("my_target").is_ok());

    let catalog = FeatureCatalog::build_with_dataset_and_registry(
        &prepared,
        &config,
        TARGET_REGISTRY,
    )?;
    assert!(
        catalog
            .descriptors
            .iter()
            .any(|descriptor| descriptor.name == "user_large_gap_up")
    );
    assert!(
        catalog
            .comparison_specs
            .keys()
            .any(|name| name.starts_with("user_gap_from_prev_close_pct"))
    );

    Ok(())
}

#[test]
fn template_documents_target_config_schema() {
    let schema: serde_json::Value = serde_json::from_str(include_str!(
        "../src/targets/my_target/target_config_schema.json"
    ))
    .expect("target config schema is valid JSON");

    assert_eq!(schema["kind"], "barsmith_target_config_schema");
    assert_eq!(schema["target"], "my_target");
    assert_eq!(schema["parameters"]["gap-threshold"]["type"], "number");
}
