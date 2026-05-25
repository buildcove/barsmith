use std::collections::{HashMap, HashSet};

use anyhow::{Context, Result};

use crate::combinator::FeaturePools;
use crate::config::{Config, PositionSizingMode};
use crate::data::ColumnarData;
use crate::feature::{ComparisonSpec, FeatureCategory};
use crate::stats;

pub(super) fn load_pruned_dataset(
    config: &mut Config,
    feature_pools: &FeaturePools,
    comparison_specs: &HashMap<String, ComparisonSpec>,
) -> Result<ColumnarData> {
    let raw_data = ColumnarData::load(&config.input_csv)
        .with_context(|| "Failed to load dataset in columnar form")?;

    // Evaluation and reporting use the filtered window; the prepared CSV
    // remains the full engineered history.
    let filtered_data = raw_data
        .filter_by_date_range(config.include_date_start, config.include_date_end)
        .with_context(|| "Failed to apply date filters to dataset")?;
    drop(raw_data);

    if config.equity_time_years.is_none() {
        if let Some(years) = infer_years_from_dataset(&filtered_data) {
            config.equity_time_years = Some(years);
        }
    }

    let reward_col = stats::detect_reward_column(&filtered_data, config)?;
    let keep_columns = required_columns_for_catalog(
        config,
        &filtered_data,
        feature_pools,
        comparison_specs,
        reward_col.as_deref(),
    );

    let pruned_data = filtered_data
        .prune_to_columns(&keep_columns)
        .with_context(|| "Failed to prune dataset to required columns")?;
    drop(filtered_data);
    Ok(pruned_data)
}

fn required_columns_for_catalog(
    config: &Config,
    data: &ColumnarData,
    feature_pools: &FeaturePools,
    comparison_specs: &HashMap<String, ComparisonSpec>,
    reward_col: Option<&str>,
) -> Vec<String> {
    let mut keep_columns: Vec<String> = Vec::new();
    keep_columns.push(config.target.clone());
    if let Some(col) = reward_col {
        keep_columns.push(col.to_string());
    }

    // Eligibility masks define trade denominators; pruning must not drop them.
    let eligible = format!("{}_eligible", config.target);
    if data.has_column(&eligible) {
        keep_columns.push(eligible);
    }
    let eligible_long = format!("{}_eligible_long", config.target);
    if data.has_column(&eligible_long) {
        keep_columns.push(eligible_long);
    }
    let eligible_short = format!("{}_eligible_short", config.target);
    if data.has_column(&eligible_short) {
        keep_columns.push(eligible_short);
    }

    // No-stacking needs target-provided exit indices to avoid overlap.
    let exit_i = format!("{}_exit_i", config.target);
    if data.has_column(&exit_i) {
        keep_columns.push(exit_i);
    }
    let exit_i_long = format!("{}_exit_i_long", config.target);
    if data.has_column(&exit_i_long) {
        keep_columns.push(exit_i_long);
    }
    let exit_i_short = format!("{}_exit_i_short", config.target);
    if data.has_column(&exit_i_short) {
        keep_columns.push(exit_i_short);
    }

    if matches!(config.position_sizing, PositionSizingMode::Contracts) {
        if let Some(col) = config.stop_distance_column.as_deref() {
            if data.has_column(col) {
                keep_columns.push(col.to_string());
            }
        }
    }

    for desc in feature_pools.descriptors() {
        match desc.category {
            FeatureCategory::Boolean => keep_columns.push(desc.name.clone()),
            FeatureCategory::FeatureVsConstant | FeatureCategory::FeatureVsFeature => {
                if let Some(spec) = comparison_specs.get(&desc.name) {
                    keep_columns.push(spec.base_feature.clone());
                    if let Some(rhs) = spec.rhs_feature.as_ref() {
                        keep_columns.push(rhs.clone());
                    }
                }
            }
            FeatureCategory::Continuous => {}
        }
    }

    // Deduplicate while preserving first-seen order.
    let mut seen_cols = HashSet::new();
    keep_columns.retain(|name| seen_cols.insert(name.clone()));
    keep_columns
}

fn infer_years_from_dataset(data: &ColumnarData) -> Option<f64> {
    let df = data.data_frame();
    let frame = df.as_ref();

    // Prefer a literal timestamp column, then fall back to the first datetime
    // column Polars inferred.
    let mut candidate = if data.has_column("timestamp") {
        frame.column("timestamp").ok()
    } else {
        None
    };

    if candidate.is_none() {
        for series in frame.columns() {
            if matches!(series.dtype(), polars::prelude::DataType::Datetime(_, _)) {
                candidate = Some(series);
                break;
            }
        }
    }

    let series = candidate?;
    let (unit, _) = match series.dtype() {
        polars::prelude::DataType::Datetime(unit, tz) => (*unit, tz.clone()),
        _ => return None,
    };

    let ca = series.datetime().ok()?;
    if ca.is_empty() {
        return None;
    }

    let first = ca.physical().get(0)?;
    let last = ca.physical().get(ca.len().saturating_sub(1))?;
    let delta_raw = (last - first).abs() as f64;
    if !delta_raw.is_finite() || delta_raw <= 0.0 {
        return None;
    }

    use polars::prelude::TimeUnit;
    let seconds = match unit {
        TimeUnit::Nanoseconds => delta_raw / 1e9,
        TimeUnit::Microseconds => delta_raw / 1e6,
        TimeUnit::Milliseconds => delta_raw / 1e3,
    };
    let years = seconds / (365.25 * 24.0 * 3600.0);
    if years > 0.0 && years.is_finite() {
        Some(years)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use tempfile::tempdir;

    use crate::config::{Direction, EvalProfileMode, ReportMetricsMode, StackingMode, StatsDetail};
    use crate::feature::FeatureDescriptor;

    use super::*;

    fn dummy_config(target: &str, direction: Direction) -> Config {
        Config {
            input_csv: PathBuf::from("dummy.csv"),
            source_csv: None,
            direction,
            target: target.to_string(),
            output_dir: PathBuf::from("dummy_out"),
            max_depth: 1,
            min_sample_size: 1,
            min_sample_size_report: 1,
            include_date_start: None,
            include_date_end: None,
            batch_size: 10,
            n_workers: 1,
            auto_batch: false,
            resume_offset: 0,
            explicit_resume_offset: false,
            max_combos: None,
            dry_run: false,
            quiet: true,
            report_metrics: ReportMetricsMode::Off,
            report_top: 5,
            force_recompute: false,
            max_drawdown: 50.0,
            max_drawdown_report: None,
            min_calmar_report: None,
            strict_min_pruning: true,
            enable_feature_pairs: false,
            feature_pairs_limit: None,
            enable_subset_pruning: false,
            catalog_hash: None,
            stats_detail: StatsDetail::Full,
            eval_profile: EvalProfileMode::Off,
            eval_device: crate::config::EvalDevice::Cpu,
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
            stacking_mode: StackingMode::Stacking,
            position_sizing: PositionSizingMode::Fractional,
            stop_distance_column: None,
            stop_distance_unit: crate::config::StopDistanceUnit::Points,
            min_contracts: 1,
            max_contracts: None,
            point_value: None,
            tick_value: None,
            margin_per_contract_dollar: None,
            require_any_features: Vec::new(),
        }
    }

    #[test]
    fn required_columns_preserve_target_eligibility_masks_when_present() -> Result<()> {
        let dir = tempdir()?;
        let csv_path = dir.path().join("eligible_prune.csv");
        std::fs::write(
            &csv_path,
            "timestamp,atr_tp_atr_stop,rr_atr_tp_atr_stop,atr_tp_atr_stop_eligible,atr_tp_atr_stop_eligible_long,atr_tp_atr_stop_eligible_short,extra\n\
             2024-01-01T00:00:00Z,true,1.0,true,true,false,1\n\
             2024-01-02T00:00:00Z,false,0.0,false,false,true,2\n",
        )?;

        let data = ColumnarData::load(&csv_path)?;
        let config = dummy_config("atr_tp_atr_stop", Direction::Long);
        let feature_pools = FeaturePools::new(Vec::<FeatureDescriptor>::new());
        let comparison_specs: HashMap<String, ComparisonSpec> = HashMap::new();

        let keep = required_columns_for_catalog(
            &config,
            &data,
            &feature_pools,
            &comparison_specs,
            Some("rr_atr_tp_atr_stop"),
        );
        let pruned = data.prune_to_columns(&keep)?;

        assert!(pruned.has_column("atr_tp_atr_stop"));
        assert!(pruned.has_column("rr_atr_tp_atr_stop"));
        assert!(pruned.has_column("atr_tp_atr_stop_eligible"));
        assert!(pruned.has_column("atr_tp_atr_stop_eligible_long"));
        assert!(pruned.has_column("atr_tp_atr_stop_eligible_short"));
        assert!(
            !pruned.has_column("extra"),
            "unrequired columns should be pruned away"
        );
        Ok(())
    }
}
