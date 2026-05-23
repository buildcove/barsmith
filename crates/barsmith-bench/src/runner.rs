use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::time::Instant;

use anyhow::{Result, anyhow};
use barsmith_core::artifact_io::{ParentDirSync, write_bytes};
use barsmith_core::protocol::sha256_file;
use chrono::Utc;

use crate::cli::RunArgs;
use crate::model::{
    BENCH_REPORT_SCHEMA_VERSION, BenchmarkEnvVar, BenchmarkEnvironment, BenchmarkReport,
    BenchmarkResult, BenchmarkStatus, BenchmarkWorkloadIdentity, CargoProfile,
};
use crate::suites;

pub use crate::model::RegressionPolicy;

pub struct Measurement {
    pub samples_ms: Vec<f64>,
    pub iterations_per_sample: u64,
    pub throughput_per_second: Option<f64>,
}

pub struct BenchmarkSpec {
    pub suite: String,
    pub name: String,
    pub fixture_tier: String,
    pub fixture_label: String,
    pub fixture_sha256: Option<String>,
    pub command: Option<String>,
    pub iterations_per_sample: u64,
    pub regression_policy: RegressionPolicy,
    pub notes: Vec<String>,
}

pub fn run(args: RunArgs) -> Result<()> {
    validate_positive("--samples", args.samples)?;
    validate_positive("--max-depth", args.max_depth)?;
    validate_positive("--min-samples", args.min_samples)?;
    validate_positive("--max-combos", args.max_combos)?;
    validate_positive("--batch-size", args.batch_size)?;
    validate_positive("--workers", args.workers)?;
    validate_budget("--median-budget-pct", args.median_budget_pct)?;
    validate_budget("--p95-budget-pct", args.p95_budget_pct)?;

    let mut warnings = Vec::new();
    let benchmarks = suites::run_suite(&args, &mut warnings)?;
    let report = BenchmarkReport {
        schema_version: BENCH_REPORT_SCHEMA_VERSION,
        generated_at: Utc::now().to_rfc3339(),
        environment: collect_environment(),
        profile: collect_profile(&args),
        workload: collect_workload(&args),
        benchmarks,
        warnings,
    };

    let out = args
        .out
        .unwrap_or_else(|| PathBuf::from("target/barsmith-bench/current.json"));
    let bytes = serde_json::to_vec_pretty(&report)?;
    write_bytes(&out, &bytes, ParentDirSync::Sync)?;

    println!("Benchmark report written: {}", out.display());
    println!(
        "Benchmarks: {} | warnings: {}",
        report.benchmarks.len(),
        report.warnings.len()
    );
    for benchmark in &report.benchmarks {
        println!(
            "{}::{} median={:.3}ms p95={:.3}ms",
            benchmark.suite, benchmark.name, benchmark.median_ms, benchmark.p95_ms
        );
    }

    Ok(())
}

fn validate_positive(name: &str, value: usize) -> Result<()> {
    if value == 0 {
        Err(anyhow!("{name} must be greater than zero"))
    } else {
        Ok(())
    }
}

fn validate_budget(name: &str, value: f64) -> Result<()> {
    if value.is_finite() && value >= 0.0 {
        Ok(())
    } else {
        Err(anyhow!("{name} must be finite and non-negative"))
    }
}

pub fn measure<F>(spec: BenchmarkSpec, args: &RunArgs, mut run_once: F) -> Result<BenchmarkResult>
where
    F: FnMut() -> Result<u64>,
{
    for _ in 0..args.warmups {
        let _ = run_once()?;
    }

    let mut samples_ms = Vec::with_capacity(args.samples);
    let mut total_work = 0u64;
    for _ in 0..args.samples {
        let started = Instant::now();
        total_work = total_work.saturating_add(run_once()?);
        let elapsed = started.elapsed();
        samples_ms.push(elapsed.as_secs_f64() * 1_000.0);
    }

    let measurement = Measurement {
        throughput_per_second: throughput(total_work, &samples_ms),
        samples_ms,
        iterations_per_sample: spec.iterations_per_sample,
    };
    summarize(spec, args, measurement)
}

fn summarize(
    spec: BenchmarkSpec,
    args: &RunArgs,
    mut measurement: Measurement,
) -> Result<BenchmarkResult> {
    if measurement.samples_ms.is_empty() {
        return Err(anyhow!("benchmark {} produced no samples", spec.name));
    }

    measurement.samples_ms.sort_by(f64::total_cmp);
    let min_ms = measurement.samples_ms[0];
    let max_ms = measurement.samples_ms[measurement.samples_ms.len() - 1];
    let median_ms = median_sorted(&measurement.samples_ms);
    let p95_ms = percentile_sorted(&measurement.samples_ms, 0.95);
    let mean_ms = mean(&measurement.samples_ms);
    let stddev_ms = stddev(&measurement.samples_ms, mean_ms);

    Ok(BenchmarkResult {
        suite: spec.suite,
        name: spec.name,
        fixture_tier: spec.fixture_tier,
        fixture_label: spec.fixture_label,
        fixture_sha256: spec.fixture_sha256,
        command: spec.command,
        samples: args.samples,
        warmups: args.warmups,
        iterations_per_sample: measurement.iterations_per_sample,
        median_ms,
        p95_ms,
        min_ms,
        max_ms,
        mean_ms,
        stddev_ms,
        throughput_per_second: measurement.throughput_per_second,
        median_budget_pct: args.median_budget_pct,
        p95_budget_pct: args.p95_budget_pct,
        regression_policy: spec.regression_policy,
        status: BenchmarkStatus::Pass,
        notes: spec.notes,
    })
}

fn median_sorted(values: &[f64]) -> f64 {
    let len = values.len();
    let mid = len / 2;
    if len % 2 == 0 {
        (values[mid - 1] + values[mid]) / 2.0
    } else {
        values[mid]
    }
}

fn percentile_sorted(values: &[f64], percentile: f64) -> f64 {
    let len = values.len();
    if len == 1 {
        return values[0];
    }
    let rank = (percentile * (len as f64 - 1.0)).ceil() as usize;
    values[rank.min(len - 1)]
}

fn mean(values: &[f64]) -> f64 {
    values.iter().sum::<f64>() / values.len() as f64
}

fn stddev(values: &[f64], mean: f64) -> f64 {
    let variance = values
        .iter()
        .map(|value| {
            let delta = value - mean;
            delta * delta
        })
        .sum::<f64>()
        / values.len() as f64;
    variance.sqrt()
}

fn throughput(total_work: u64, samples_ms: &[f64]) -> Option<f64> {
    let elapsed_seconds = samples_ms.iter().sum::<f64>() / 1_000.0;
    if elapsed_seconds > 0.0 && total_work > 0 {
        Some(total_work as f64 / elapsed_seconds)
    } else {
        None
    }
}

fn collect_profile(args: &RunArgs) -> CargoProfile {
    CargoProfile {
        label: args.profile_label.clone(),
        cargo_profile: "release".to_string(),
        rustflags: std::env::var("RUSTFLAGS").ok(),
        cargo_target_dir: std::env::var("CARGO_TARGET_DIR").ok(),
        features: vec![
            "crates/barsmith-core/bench-api".to_string(),
            "crates/barsmith-core/gpu".to_string(),
            "crates/barsmith-core/simd-eval".to_string(),
        ],
    }
}

fn collect_workload(args: &RunArgs) -> BenchmarkWorkloadIdentity {
    let fixture_meta = fs::metadata(&args.fixture_csv).ok();
    BenchmarkWorkloadIdentity {
        command_line: std::env::args().collect(),
        suite: args.suite.clone(),
        fixture_csv: args.fixture_csv.display().to_string(),
        fixture_csv_size_bytes: fixture_meta.map(|meta| meta.len()),
        fixture_csv_sha256: sha256_file(&args.fixture_csv).ok(),
        work_dir: args.work_dir.display().to_string(),
        max_depth: args.max_depth,
        min_samples: args.min_samples,
        max_combos: args.max_combos,
        batch_size: args.batch_size,
        workers: args.workers,
        eval_device: args.eval_device.clone(),
        runtime_env: [
            "BARSMITH_PERF_SUITE",
            "BARSMITH_EVAL_DEVICE",
            "BARSMITH_PERF_SAMPLES",
            "BARSMITH_PERF_WARMUPS",
            "BARSMITH_BENCH_MAX_DEPTH",
            "BARSMITH_BENCH_MIN_SAMPLES",
            "BARSMITH_BENCH_MAX_COMBOS",
            "BARSMITH_BENCH_BATCH_SIZE",
            "BARSMITH_BENCH_WORKERS",
            "BARSMITH_CARGO_BUILD_JOBS",
            "RUSTFLAGS",
            "CARGO_TARGET_DIR",
        ]
        .into_iter()
        .map(|name| BenchmarkEnvVar {
            name: name.to_string(),
            value: std::env::var(name).ok(),
        })
        .collect(),
    }
}

fn collect_environment() -> BenchmarkEnvironment {
    BenchmarkEnvironment {
        git_sha: command_stdout("git", &["rev-parse", "--short=12", "HEAD"]),
        git_dirty: command_stdout("git", &["status", "--short"])
            .is_some_and(|status| !status.trim().is_empty()),
        rustc_version: command_stdout("rustc", &["-V"]),
        target_triple: rustc_host_triple(),
        os: std::env::consts::OS.to_string(),
        arch: std::env::consts::ARCH.to_string(),
        cpu_model: cpu_model(),
    }
}

fn rustc_host_triple() -> Option<String> {
    let verbose = command_stdout("rustc", &["-vV"])?;
    verbose
        .lines()
        .find_map(|line| line.strip_prefix("host: "))
        .map(str::to_string)
}

fn cpu_model() -> Option<String> {
    if cfg!(target_os = "macos") {
        command_stdout("sysctl", &["-n", "machdep.cpu.brand_string"])
    } else if cfg!(target_os = "linux") {
        fs::read_to_string("/proc/cpuinfo").ok().and_then(|text| {
            text.lines()
                .find_map(|line| line.strip_prefix("model name"))
                .and_then(|line| line.split_once(':').map(|(_, model)| model.trim()))
                .map(str::to_string)
        })
    } else {
        None
    }
}

fn command_stdout(command: &str, args: &[&str]) -> Option<String> {
    let output = Command::new(command).args(args).output().ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8(output.stdout).ok()?;
    let trimmed = text.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::RunArgs;
    use crate::model::RegressionPolicy;

    fn run_args(samples: usize) -> RunArgs {
        RunArgs {
            suite: "stats".to_string(),
            samples,
            warmups: 0,
            out: None,
            profile_label: "test-profile".to_string(),
            fixture_csv: PathBuf::from("fixture.csv"),
            work_dir: PathBuf::from("target/test-work"),
            barsmith_bin: None,
            max_depth: 2,
            min_samples: 25,
            max_combos: 200,
            batch_size: 200,
            workers: 1,
            eval_device: "cpu".to_string(),
            median_budget_pct: 3.0,
            p95_budget_pct: 5.0,
        }
    }

    fn spec() -> BenchmarkSpec {
        BenchmarkSpec {
            suite: "stats".to_string(),
            name: "median-convention".to_string(),
            fixture_tier: "unit".to_string(),
            fixture_label: "synthetic".to_string(),
            fixture_sha256: None,
            command: None,
            iterations_per_sample: 1,
            regression_policy: RegressionPolicy::HardGate,
            notes: Vec::new(),
        }
    }

    #[test]
    fn summarize_averages_even_length_medians() {
        let result = summarize(
            spec(),
            &run_args(4),
            Measurement {
                samples_ms: vec![7.0, 1.0, 5.0, 3.0],
                iterations_per_sample: 1,
                throughput_per_second: None,
            },
        )
        .expect("summary");

        assert_eq!(result.median_ms, 4.0);
        assert_eq!(result.min_ms, 1.0);
        assert_eq!(result.max_ms, 7.0);
        assert_eq!(result.mean_ms, 4.0);
    }
}
