use std::path::PathBuf;

use clap::{Args, Parser, Subcommand, ValueEnum};

use crate::model::ComparisonContext;

impl ValueEnum for ComparisonContext {
    fn value_variants<'a>() -> &'a [Self] {
        &[Self::SameCommit, Self::CandidateCommit]
    }

    fn to_possible_value(&self) -> Option<clap::builder::PossibleValue> {
        match self {
            Self::SameCommit => Some(clap::builder::PossibleValue::new("same-commit")),
            Self::CandidateCommit => Some(clap::builder::PossibleValue::new("candidate-commit")),
        }
    }
}

#[derive(Parser, Debug)]
#[command(
    name = "barsmith-bench",
    about = "Run and compare Barsmith performance benchmarks"
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand, Debug)]
pub enum Command {
    /// Run a benchmark suite and write structured JSON.
    Run(RunArgs),
    /// Compare two benchmark JSON reports and enforce regression budgets.
    Compare(CompareArgs),
}

#[derive(Args, Debug, Clone)]
pub struct RunArgs {
    /// Suite to run: smoke, production-hot-path, all, combinator, comb-eval,
    /// comb-profile, comb-depth5, gpu-count-first, target-generation, bitset,
    /// stats, comb-cli, results-cli, strict-eval, or select-validate.
    /// target-generation requires --features target-generation.
    #[arg(long = "suite", default_value = "smoke")]
    pub suite: String,

    /// Timed samples per benchmark.
    #[arg(long = "samples", default_value_t = 21, value_parser = parse_positive_usize)]
    pub samples: usize,

    /// Untimed warmup samples per benchmark.
    #[arg(long = "warmups", default_value_t = 5)]
    pub warmups: usize,

    /// Output JSON path.
    #[arg(long = "out", value_hint = clap::ValueHint::FilePath)]
    pub out: Option<PathBuf>,

    /// Label for the Cargo/profile settings under test.
    #[arg(long = "profile-label", default_value = "release-native")]
    pub profile_label: String,

    /// Fixture CSV used by CLI benchmark suites.
    #[arg(long = "fixture-csv", default_value = "tests/data/ohlcv_tiny.csv")]
    pub fixture_csv: PathBuf,

    /// Working directory for generated benchmark run folders.
    #[arg(long = "work-dir", default_value = "target/barsmith-bench/work")]
    pub work_dir: PathBuf,

    /// Existing target wrapper binary for CLI suites. If omitted, uses target/release/barsmith-example.
    #[arg(long = "barsmith-bin", value_hint = clap::ValueHint::FilePath)]
    pub barsmith_bin: Option<PathBuf>,

    #[arg(long = "max-depth", default_value_t = 2, value_parser = parse_positive_usize)]
    pub max_depth: usize,

    #[arg(long = "min-samples", default_value_t = 25, value_parser = parse_positive_usize)]
    pub min_samples: usize,

    #[arg(long = "max-combos", default_value_t = 200, value_parser = parse_positive_usize)]
    pub max_combos: usize,

    #[arg(long = "batch-size", default_value_t = 200, value_parser = parse_positive_usize)]
    pub batch_size: usize,

    #[arg(long = "workers", default_value_t = 1, value_parser = parse_positive_usize)]
    pub workers: usize,

    /// Device mode forwarded to CLI combination benchmarks.
    ///
    /// `auto` uses GPU count-first pruning when the runtime backend is
    /// available and falls back to the CPU reference path otherwise.
    #[arg(long = "eval-device", default_value = "auto")]
    pub eval_device: String,

    /// Median regression budget recorded in the benchmark report.
    #[arg(long = "median-budget-pct", default_value_t = 3.0, value_parser = parse_nonnegative_f64)]
    pub median_budget_pct: f64,

    /// p95 regression budget recorded in the benchmark report.
    #[arg(long = "p95-budget-pct", default_value_t = 5.0, value_parser = parse_nonnegative_f64)]
    pub p95_budget_pct: f64,
}

#[derive(Args, Debug)]
pub struct CompareArgs {
    #[arg(long = "baseline", value_hint = clap::ValueHint::FilePath)]
    pub baseline: PathBuf,

    #[arg(long = "candidate", value_hint = clap::ValueHint::FilePath)]
    pub candidate: PathBuf,

    #[arg(long = "out", value_hint = clap::ValueHint::FilePath)]
    pub out: Option<PathBuf>,

    #[arg(long = "markdown-out", value_hint = clap::ValueHint::FilePath)]
    pub markdown_out: Option<PathBuf>,

    #[arg(long = "median-budget-pct", default_value_t = 3.0, value_parser = parse_nonnegative_f64)]
    pub median_budget_pct: f64,

    #[arg(long = "p95-budget-pct", default_value_t = 5.0, value_parser = parse_nonnegative_f64)]
    pub p95_budget_pct: f64,

    /// Git identity comparison mode.
    ///
    /// `same-commit` requires identical clean SHAs. `candidate-commit` allows
    /// the candidate SHA to differ from the baseline while still rejecting
    /// dirty trees and all workload/runtime drift.
    #[arg(long = "comparison-context", default_value_t = ComparisonContext::SameCommit)]
    pub comparison_context: ComparisonContext,

    #[arg(long = "fail-on-regression", default_value_t = false)]
    pub fail_on_regression: bool,

    /// Compare a targeted candidate suite against a larger baseline report.
    ///
    /// This ignores baseline rows that are outside the candidate and suppresses
    /// suite/work-directory workload identity differences that are expected
    /// when extracting one hot-path suite from a smoke or all-suite baseline.
    #[arg(long = "allow-candidate-subset", default_value_t = false)]
    pub allow_candidate_subset: bool,
}

fn parse_nonnegative_f64(value: &str) -> Result<f64, String> {
    let parsed = value
        .parse::<f64>()
        .map_err(|error| format!("expected a finite non-negative number: {error}"))?;
    if parsed.is_finite() && parsed >= 0.0 {
        Ok(parsed)
    } else {
        Err("value must be finite and non-negative".to_string())
    }
}

fn parse_positive_usize(value: &str) -> Result<usize, String> {
    let parsed = value
        .parse::<usize>()
        .map_err(|error| format!("expected a positive integer: {error}"))?;
    if parsed == 0 {
        Err("value must be greater than zero".to_string())
    } else {
        Ok(parsed)
    }
}

#[cfg(test)]
mod tests {
    use super::Cli;
    use clap::Parser;

    #[test]
    fn run_rejects_zero_workload_sizes() {
        for flag in [
            "--samples",
            "--max-depth",
            "--min-samples",
            "--max-combos",
            "--batch-size",
            "--workers",
        ] {
            let error = Cli::try_parse_from(["barsmith-bench", "run", flag, "0"])
                .expect_err("zero workload values should fail closed")
                .to_string();
            assert!(error.contains("greater than zero"), "{flag}: {error}");
        }
    }

    #[test]
    fn run_rejects_overflowing_workload_sizes() {
        for flag in [
            "--samples",
            "--max-depth",
            "--min-samples",
            "--max-combos",
            "--batch-size",
            "--workers",
        ] {
            let error = Cli::try_parse_from([
                "barsmith-bench",
                "run",
                flag,
                "999999999999999999999999999999",
            ])
            .expect_err("overflowing workload values should fail closed")
            .to_string();
            assert!(error.contains("positive integer"), "{flag}: {error}");
        }
    }

    #[test]
    fn run_rejects_overflowing_warmups() {
        Cli::try_parse_from([
            "barsmith-bench",
            "run",
            "--warmups",
            "999999999999999999999999999999",
        ])
        .expect_err("overflowing warmup counts should fail closed");
    }

    #[test]
    fn budgets_must_be_real_numbers() {
        let run_error =
            Cli::try_parse_from(["barsmith-bench", "run", "--median-budget-pct", "NaN"])
                .expect_err("NaN run budgets should fail closed")
                .to_string();
        assert!(run_error.contains("finite and non-negative"));

        let run_overflow_error =
            Cli::try_parse_from(["barsmith-bench", "run", "--median-budget-pct", "1e999"])
                .expect_err("overflowing run budgets should fail closed")
                .to_string();
        assert!(run_overflow_error.contains("finite and non-negative"));

        let compare_error = Cli::try_parse_from([
            "barsmith-bench",
            "compare",
            "--baseline",
            "baseline.json",
            "--candidate",
            "candidate.json",
            "--p95-budget-pct=-1",
        ])
        .expect_err("negative compare budgets should fail closed")
        .to_string();
        assert!(compare_error.contains("finite and non-negative"));

        let compare_overflow_error = Cli::try_parse_from([
            "barsmith-bench",
            "compare",
            "--baseline",
            "baseline.json",
            "--candidate",
            "candidate.json",
            "--p95-budget-pct=1e999",
        ])
        .expect_err("overflowing compare budgets should fail closed")
        .to_string();
        assert!(compare_overflow_error.contains("finite and non-negative"));
    }
}
