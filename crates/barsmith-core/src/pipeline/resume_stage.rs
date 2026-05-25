use std::fs;

use anyhow::{Result, anyhow};
use tracing::{info, warn};

use crate::config::Config;

use super::telemetry::format_int;

pub(super) struct ExistingResultSurface {
    #[cfg(test)]
    pub(super) prior_parquet_batches: usize,
    pub(super) had_existing_results: bool,
    pub(super) prior_results_retained: bool,
}

pub(super) fn inspect_existing_results(config: &Config, verbose: bool) -> ExistingResultSurface {
    let prior_parquet_batches = count_existing_result_parts(config);
    let had_existing_results = prior_parquet_batches > 0;
    if verbose {
        if had_existing_results {
            if config.force_recompute {
                info!(
                    prior_batches = %format_int(prior_parquet_batches as u64),
                    "Found existing results_parquet batches; force_recompute=true will clear prior results for this run"
                );
            } else {
                info!(
                    prior_batches = %format_int(prior_parquet_batches as u64),
                    "Found existing results_parquet batches; this run will extend the cumulative surface"
                );
            }
        } else {
            info!("No existing results_parquet batches; starting fresh cumulative surface");
        }
    }

    ExistingResultSurface {
        #[cfg(test)]
        prior_parquet_batches,
        had_existing_results,
        prior_results_retained: had_existing_results && !config.force_recompute,
    }
}

pub(super) fn apply_resume_metadata(config: &mut Config, resume_offset: u64, verbose: bool) {
    if !config.explicit_resume_offset && config.resume_offset == 0 && resume_offset > 0 {
        config.resume_offset = resume_offset;
        if verbose {
            info!(resume_offset, "Resuming from cumulative metadata");
        }
    }
}

pub(super) fn prepare_combination_window(
    config: &Config,
    theoretical: u128,
    verbose: bool,
) -> Result<Option<u64>> {
    if config.resume_offset as u128 > theoretical {
        warn!(
            resume_offset = %format_int(config.resume_offset),
            theoretical_total = %format_int(theoretical),
            "Resume offset exceeds theoretical combination count; no new combinations will be enumerated this run"
        );
    }
    let remaining = theoretical.saturating_sub(config.resume_offset as u128);
    if verbose {
        info!(
            resume_offset = %format_int(config.resume_offset),
            remaining_combos = %format_int(remaining),
            "Combination window prepared"
        );
    }
    if remaining == 0 && config.resume_offset > 0 {
        info!(
            resume_offset = %format_int(config.resume_offset),
            "All theoretical combinations have already been enumerated for this configuration"
        );
    }
    if remaining > u64::MAX as u128 {
        return Err(anyhow!(
            "Remaining combination count ({}) exceeds u64::MAX. \
             Consider running depths separately or reducing catalog size.",
            remaining
        ));
    }
    Ok(Some(remaining as u64))
}

fn count_existing_result_parts(config: &Config) -> usize {
    let results_dir = config.output_dir.join("results_parquet");
    let mut count = 0usize;
    if results_dir.exists() {
        if let Ok(entries) = fs::read_dir(&results_dir) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.starts_with("part-") && name.ends_with(".parquet") {
                    count += 1;
                }
            }
        }
    }
    count
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use crate::config::{
        Direction, EvalDevice, EvalProfileMode, PositionSizingMode, ReportMetricsMode,
        StackingMode, StatsDetail,
    };

    use super::*;

    fn dummy_config(output_dir: PathBuf) -> Config {
        Config {
            input_csv: PathBuf::from("dummy.csv"),
            source_csv: None,
            direction: Direction::Long,
            target: "target".to_string(),
            output_dir,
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
            eval_device: EvalDevice::Cpu,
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
    fn existing_result_surface_counts_only_parquet_parts() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let results_dir = temp.path().join("results_parquet");
        fs::create_dir_all(&results_dir)?;
        fs::write(results_dir.join("part-000000.parquet"), b"")?;
        fs::write(results_dir.join("part-000001.parquet"), b"")?;
        fs::write(results_dir.join("part-000001.tmp"), b"")?;
        fs::write(results_dir.join("metadata.parquet"), b"")?;

        let config = dummy_config(temp.path().to_path_buf());
        let surface = inspect_existing_results(&config, false);

        assert_eq!(surface.prior_parquet_batches, 2);
        assert!(surface.had_existing_results);
        assert!(surface.prior_results_retained);
        Ok(())
    }

    #[test]
    fn explicit_resume_offset_overrides_metadata_offset() {
        let mut config = dummy_config(PathBuf::from("dummy_out"));
        config.resume_offset = 7;
        config.explicit_resume_offset = true;

        apply_resume_metadata(&mut config, 42, false);

        assert_eq!(config.resume_offset, 7);
    }

    #[test]
    fn combination_window_caps_to_remaining_count() -> Result<()> {
        let mut config = dummy_config(PathBuf::from("dummy_out"));
        config.resume_offset = 40;

        let remaining = prepare_combination_window(&config, 42, false)?;

        assert_eq!(remaining, Some(2));
        Ok(())
    }
}
