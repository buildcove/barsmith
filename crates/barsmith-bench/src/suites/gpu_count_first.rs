use anyhow::Result;
use barsmith_core::benchmark::BenchmarkGpuCountFirst;

use crate::cli::RunArgs;
use crate::model::BenchmarkResult;
use crate::runner::{BenchmarkSpec, RegressionPolicy, measure};

pub fn run(args: &RunArgs) -> Result<Vec<BenchmarkResult>> {
    let rows = args.batch_size.max(65_536);
    let feature_count = 192usize;
    let depth = args.max_depth.max(5);
    let combinations = args.max_combos.max(250_000);
    let mut fixture = BenchmarkGpuCountFirst::new(rows, feature_count, depth, combinations)?;

    Ok(vec![measure(
        BenchmarkSpec {
            suite: "gpu-count-first".to_string(),
            name: "synthetic-large-count-first".to_string(),
            fixture_tier: "synthetic".to_string(),
            fixture_label: format!(
                "rows={rows},features={feature_count},depth={depth},combinations={combinations}"
            ),
            fixture_sha256: None,
            command: None,
            iterations_per_sample: combinations as u64,
            regression_policy: RegressionPolicy::HardGate,
            notes: vec![
                "Exercises the portable GPU count-first engine directly without CLI startup or storage noise."
                    .to_string(),
            ],
        },
        args,
        || fixture.count_checksum().map(|count| count as u64),
    )?])
}
