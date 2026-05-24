use std::hint::black_box;

use anyhow::Result;
use barsmith_core::stats::{
    benchmark_core_statistics_checksum_for_returns, benchmark_core_statistics_fixture,
    benchmark_search_core_no_stacking_checksum, benchmark_search_core_stacking_checksum,
    benchmark_search_drawdown_stop_checksum, benchmark_search_full_no_stacking_checksum,
    benchmark_search_full_stacking_checksum,
};

use crate::cli::RunArgs;
use crate::model::BenchmarkResult;
use crate::runner::{BenchmarkSpec, RegressionPolicy, measure};

pub fn run(args: &RunArgs) -> Result<Vec<BenchmarkResult>> {
    const REPEATS: usize = 512;

    let returns = benchmark_core_statistics_fixture(8_192);
    Ok(vec![
        measure(
            BenchmarkSpec {
                suite: "stats".to_string(),
                name: "core-statistics-8192x512".to_string(),
                fixture_tier: "synthetic".to_string(),
                fixture_label: format!("rows=8192,repeats={REPEATS}"),
                fixture_sha256: None,
                command: None,
                iterations_per_sample: REPEATS as u64,
                regression_policy: RegressionPolicy::HardGate,
                notes: vec![
                    "Exercises the core statistics path used during high-throughput sweeps."
                        .to_string(),
                ],
            },
            args,
            || {
                let checksum = benchmark_core_statistics_checksum_for_returns(&returns, REPEATS);
                black_box(checksum);
                Ok(REPEATS as u64)
            },
        )?,
        measure(
            BenchmarkSpec {
                suite: "stats".to_string(),
                name: "search-core-no-stacking-65536x1024".to_string(),
                fixture_tier: "synthetic".to_string(),
                fixture_label: "rows=65536,repeats=1024,no_stacking,contracts".to_string(),
                fixture_sha256: None,
                command: None,
                iterations_per_sample: 1_024,
                regression_policy: RegressionPolicy::HardGate,
                notes: vec![
                    "Exercises normal core no-stacking contract evaluation without the drawdown-stop shortcut. This is a production search hot path and is enforced by the refreshed same-machine baseline."
                        .to_string(),
                ],
            },
            args,
            || {
                let checksum = benchmark_search_core_no_stacking_checksum(65_536, 1_024);
                black_box(checksum);
                Ok(1_024)
            },
        )?,
        measure(
            BenchmarkSpec {
                suite: "stats".to_string(),
                name: "search-full-no-stacking-65536x256".to_string(),
                fixture_tier: "synthetic".to_string(),
                fixture_label: "rows=65536,repeats=256,no_stacking,contracts,full_stats"
                    .to_string(),
                fixture_sha256: None,
                command: None,
                iterations_per_sample: 256,
                regression_policy: RegressionPolicy::HardGate,
                notes: vec![
                    "Exercises full-detail no-stacking contract evaluation, including RR/risk collection and percentile metrics. This is a production report hot path and is enforced by the refreshed same-machine baseline."
                        .to_string(),
                ],
            },
            args,
            || {
                let checksum = benchmark_search_full_no_stacking_checksum(65_536, 256);
                black_box(checksum);
                Ok(256)
            },
        )?,
        measure(
            BenchmarkSpec {
                suite: "stats".to_string(),
                name: "search-core-stacking-65536x1024".to_string(),
                fixture_tier: "synthetic".to_string(),
                fixture_label: "rows=65536,repeats=1024,stacking,contracts".to_string(),
                fixture_sha256: None,
                command: None,
                iterations_per_sample: 1_024,
                regression_policy: RegressionPolicy::HardGate,
                notes: vec![
                    "Exercises normal core stacking contract evaluation. This is a production search hot path and is enforced by the refreshed same-machine baseline."
                        .to_string(),
                ],
            },
            args,
            || {
                let checksum = benchmark_search_core_stacking_checksum(65_536, 1_024);
                black_box(checksum);
                Ok(1_024)
            },
        )?,
        measure(
            BenchmarkSpec {
                suite: "stats".to_string(),
                name: "search-full-stacking-65536x256".to_string(),
                fixture_tier: "synthetic".to_string(),
                fixture_label: "rows=65536,repeats=256,stacking,contracts,full_stats".to_string(),
                fixture_sha256: None,
                command: None,
                iterations_per_sample: 256,
                regression_policy: RegressionPolicy::HardGate,
                notes: vec![
                    "Exercises full-detail stacking contract evaluation, including RR/risk collection and percentile metrics. This is a production report hot path and is enforced by the refreshed same-machine baseline."
                        .to_string(),
                ],
            },
            args,
            || {
                let checksum = benchmark_search_full_stacking_checksum(65_536, 256);
                black_box(checksum);
                Ok(256)
            },
        )?,
        measure(
            BenchmarkSpec {
                suite: "stats".to_string(),
                name: "search-drawdown-stop-65536x8192".to_string(),
                fixture_tier: "synthetic".to_string(),
                fixture_label: "rows=65536,repeats=8192,no_stacking,contracts,max_drawdown=30"
                    .to_string(),
                fixture_sha256: None,
                command: None,
                iterations_per_sample: 8_192,
                regression_policy: RegressionPolicy::HardGate,
                notes: vec![
                    "Exercises the comb search shortcut that stops core no-stacking contract evaluation after the max-drawdown storage gate is already breached."
                        .to_string(),
                ],
            },
            args,
            || {
                let checksum = benchmark_search_drawdown_stop_checksum(65_536, 8_192);
                black_box(checksum);
                Ok(8_192)
            },
        )?,
    ])
}
