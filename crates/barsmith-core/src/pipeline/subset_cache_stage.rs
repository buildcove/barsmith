use std::path::PathBuf;
use std::thread;
use std::time::Instant;

use anyhow::Result;
use tracing::{info, warn};

use crate::config::Config;
use crate::subset_pruning::{SUBSET_CACHE_CAPACITY, SubsetCacheSaver, SubsetPruningCache};

use super::telemetry::format_int;

pub(super) struct SubsetCacheStage {
    path: Option<PathBuf>,
    cache: Option<SubsetPruningCache>,
    saver: Option<SubsetCacheSaver>,
    handle: Option<thread::JoinHandle<()>>,
}

impl SubsetCacheStage {
    pub(super) fn new(config: &Config) -> Result<Self> {
        if !config.enable_subset_pruning {
            return Ok(Self {
                path: None,
                cache: None,
                saver: None,
                handle: None,
            });
        }

        let path = subset_cache_path(config);
        let cache = Some(load_cache(path.as_ref()));
        let (saver, handle) = if let Some(path) = path.clone() {
            let (saver, handle) = SubsetCacheSaver::new(path)?;
            (Some(saver), Some(handle))
        } else {
            (None, None)
        };

        Ok(Self {
            path,
            cache,
            saver,
            handle,
        })
    }

    #[cfg(test)]
    pub(super) fn path(&self) -> Option<&PathBuf> {
        self.path.as_ref()
    }

    pub(super) fn cache(&self) -> Option<&SubsetPruningCache> {
        self.cache.as_ref()
    }

    pub(super) fn processing_parts(
        &mut self,
    ) -> (
        Option<&PathBuf>,
        Option<&SubsetCacheSaver>,
        &mut Option<SubsetPruningCache>,
    ) {
        (self.path.as_ref(), self.saver.as_ref(), &mut self.cache)
    }

    pub(super) fn finish(mut self) {
        if let Some(cache) = self.cache.as_ref() {
            if let Some(saver) = self.saver.take() {
                let snapshot = cache.keys_snapshot();
                saver.enqueue_blocking(snapshot);
            }
        } else {
            let _ = self.saver.take();
        }

        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn subset_cache_path(config: &Config) -> Option<PathBuf> {
    let mut path = config.output_dir.clone();
    let hash = config.catalog_hash.as_deref()?;
    path.push(format!("subset_pruning_cache_{hash}.bin"));
    Some(path)
}

fn load_cache(path: Option<&PathBuf>) -> SubsetPruningCache {
    let Some(path) = path else {
        return SubsetPruningCache::new(SUBSET_CACHE_CAPACITY);
    };

    let load_start = Instant::now();
    match SubsetPruningCache::load_from_file(path, SUBSET_CACHE_CAPACITY) {
        Ok(cache) => {
            let load_ms = (load_start.elapsed().as_secs_f32() * 1000.0).round() as u64;
            info!(
                entries = cache.len(),
                load_ms = %format_int(load_ms),
                path = %path.display(),
                "Subset pruning cache loaded"
            );
            cache
        }
        Err(error) => {
            let load_ms = (load_start.elapsed().as_secs_f32() * 1000.0).round() as u64;
            warn!(
                ?error,
                load_ms = %format_int(load_ms),
                path = %path.display(),
                "Failed to load subset pruning cache; starting empty"
            );
            SubsetPruningCache::new(SUBSET_CACHE_CAPACITY)
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use crate::config::{
        Direction, EvalDevice, EvalProfileMode, ReportMetricsMode, StackingMode, StatsDetail,
    };

    use super::*;

    fn dummy_config() -> Config {
        Config {
            input_csv: PathBuf::from("dummy.csv"),
            source_csv: None,
            direction: Direction::Long,
            target: "target".to_string(),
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
            position_sizing: crate::config::PositionSizingMode::Fractional,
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
    fn disabled_subset_cache_stage_has_no_cache_or_path() {
        let config = dummy_config();

        let stage = SubsetCacheStage::new(&config).expect("stage should build");

        assert!(stage.path().is_none());
        assert!(stage.cache().is_none());
    }

    #[test]
    fn enabled_subset_cache_without_catalog_hash_uses_memory_only_cache() {
        let mut config = dummy_config();
        config.enable_subset_pruning = true;

        let stage = SubsetCacheStage::new(&config).expect("stage should build");

        assert!(stage.path().is_none());
        assert!(stage.cache().is_some());
        stage.finish();
    }

    #[test]
    fn subset_cache_path_uses_catalog_hash() {
        let mut config = dummy_config();
        config.catalog_hash = Some("abc123".to_string());

        let path = subset_cache_path(&config).expect("path should exist");

        assert_eq!(
            path,
            PathBuf::from("dummy_out/subset_pruning_cache_abc123.bin")
        );
    }
}
