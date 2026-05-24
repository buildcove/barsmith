use anyhow::Result;
use barsmith_core::benchmark::BenchmarkCombSearch;

use crate::cli::RunArgs;
use crate::model::BenchmarkResult;
use crate::runner::{BenchmarkSpec, RegressionPolicy, measure};

pub fn run(args: &RunArgs) -> Result<Vec<BenchmarkResult>> {
    let max_depth = args.max_depth.max(5);
    let scan_combinations = args.max_combos.max(4_096);
    let count_combinations = args.max_combos.max(65_536);
    let light_combinations = args.max_combos.max(65_536);
    let fixture = BenchmarkCombSearch::new(65_536, 128, max_depth);
    let base_label = format!("rows=65536,features=128,depth={max_depth}");

    Ok(vec![
        measure(
            BenchmarkSpec {
                suite: "comb-profile".to_string(),
                name: "enumeration-depth5".to_string(),
                fixture_tier: "synthetic".to_string(),
                fixture_label: format!("{base_label},combos={light_combinations}"),
                fixture_sha256: None,
                command: None,
                iterations_per_sample: light_combinations as u64,
                regression_policy: RegressionPolicy::HardGate,
                notes: vec![
                    "Isolates deterministic combination enumeration and rank/unrank offset handling without mask work."
                        .to_string(),
                ],
            },
            args,
            || {
                let checksum = fixture.enumerate_checksum(light_combinations);
                std::hint::black_box(checksum);
                Ok(light_combinations as u64)
            },
        )?,
        measure(
            BenchmarkSpec {
                suite: "comb-profile".to_string(),
                name: "support-order-depth5".to_string(),
                fixture_tier: "synthetic".to_string(),
                fixture_label: format!("{base_label},combos={light_combinations}"),
                fixture_sha256: None,
                command: None,
                iterations_per_sample: light_combinations as u64,
                regression_policy: RegressionPolicy::HardGate,
                notes: vec![
                    "Isolates per-combination mask lookup and support-order sorting before count-first or full scans."
                        .to_string(),
                ],
            },
            args,
            || {
                let checksum = fixture.support_order_checksum(light_combinations);
                std::hint::black_box(checksum);
                Ok(light_combinations as u64)
            },
        )?,
        measure(
            BenchmarkSpec {
                suite: "comb-profile".to_string(),
                name: "count-first-depth5".to_string(),
                fixture_tier: "synthetic".to_string(),
                fixture_label: format!("{base_label},combos={count_combinations}"),
                fixture_sha256: None,
                command: None,
                iterations_per_sample: count_combinations as u64,
                regression_policy: RegressionPolicy::HardGate,
                notes: vec![
                    "Isolates CPU count-first support rejection with the same gated masks used by the full scan benchmark."
                        .to_string(),
                ],
            },
            args,
            || {
                let checksum = fixture.count_first_checksum(count_combinations);
                std::hint::black_box(checksum);
                Ok(count_combinations as u64)
            },
        )?,
        measure(
            BenchmarkSpec {
                suite: "comb-profile".to_string(),
                name: "gated-scan-depth5".to_string(),
                fixture_tier: "synthetic".to_string(),
                fixture_label: format!("{base_label},combos={scan_combinations}"),
                fixture_sha256: None,
                command: None,
                iterations_per_sample: scan_combinations as u64,
                regression_policy: RegressionPolicy::HardGate,
                notes: vec![
                    "Isolates accepted-candidate gated mask intersection and hit callback work without filesystem writes."
                        .to_string(),
                ],
            },
            args,
            || {
                let checksum = fixture.scan_checksum_from(
                    fixture.depth_start_offset(max_depth),
                    scan_combinations,
                );
                std::hint::black_box(checksum);
                Ok(scan_combinations as u64)
            },
        )?,
    ])
}
