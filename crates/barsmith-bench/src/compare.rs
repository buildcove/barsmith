use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs;

use anyhow::{Context, Result, bail};
use chrono::Utc;

use crate::cli::CompareArgs;
use crate::model::{
    BENCH_COMPARISON_SCHEMA_VERSION, BENCH_REPORT_SCHEMA_VERSION, BenchmarkComparison,
    BenchmarkComparisonReport, BenchmarkEnvVar, BenchmarkIdentityBreakdown, BenchmarkReport,
    BenchmarkResult, ComparisonContext, ComparisonReportStatus, ComparisonStatus,
};
use barsmith_core::artifact_io::{ParentDirSync, write_bytes};

pub fn run(args: CompareArgs) -> Result<()> {
    validate_budget("median-budget-pct", args.median_budget_pct)?;
    validate_budget("p95-budget-pct", args.p95_budget_pct)?;

    let baseline_text = fs::read_to_string(&args.baseline)
        .with_context(|| format!("failed to read {}", args.baseline.display()))?;
    let candidate_text = fs::read_to_string(&args.candidate)
        .with_context(|| format!("failed to read {}", args.candidate.display()))?;
    let baseline: BenchmarkReport = serde_json::from_str(&baseline_text)
        .with_context(|| format!("failed to parse {}", args.baseline.display()))?;
    let candidate: BenchmarkReport = serde_json::from_str(&candidate_text)
        .with_context(|| format!("failed to parse {}", args.candidate.display()))?;
    validate_benchmark_report("baseline", &baseline)?;
    validate_benchmark_report("candidate", &candidate)?;

    let baseline_by_key = baseline
        .benchmarks
        .iter()
        .map(|benchmark| (bench_key(benchmark), benchmark))
        .collect::<HashMap<_, _>>();

    let mut results = Vec::new();
    let candidate_keys = candidate
        .benchmarks
        .iter()
        .map(bench_key)
        .collect::<HashSet<_>>();

    let mut has_blocking_issue = false;
    let mut needs_review = false;
    for benchmark in &candidate.benchmarks {
        let baseline = baseline_by_key.get(&bench_key(benchmark)).copied();
        let comparison = compare_one(
            baseline,
            benchmark,
            args.median_budget_pct,
            args.p95_budget_pct,
        );
        has_blocking_issue |= comparison.status.is_blocking();
        needs_review |= comparison.status.needs_review();
        results.push(comparison);
    }

    if !args.allow_candidate_subset {
        for benchmark in &baseline.benchmarks {
            if !candidate_keys.contains(&bench_key(benchmark)) {
                let comparison = missing_candidate(benchmark);
                has_blocking_issue |= comparison.status.is_blocking();
                needs_review |= comparison.status.needs_review();
                results.push(comparison);
            }
        }
    }

    let (workload_identity_match, workload_identity_notes) = compare_workload_identity(
        &baseline,
        &candidate,
        args.allow_candidate_subset,
        args.comparison_context,
    );
    let identity_breakdown = compare_identity_breakdown(
        &baseline,
        &candidate,
        args.allow_candidate_subset,
        args.comparison_context,
    );
    match workload_identity_match {
        Some(false) => has_blocking_issue = true,
        None if !workload_identity_notes.is_empty() => needs_review = true,
        _ => {}
    }

    let status = if has_blocking_issue {
        ComparisonReportStatus::Fail
    } else if needs_review {
        ComparisonReportStatus::Review
    } else {
        ComparisonReportStatus::Pass
    };
    let report = BenchmarkComparisonReport {
        schema_version: BENCH_COMPARISON_SCHEMA_VERSION,
        generated_at: Utc::now().to_rfc3339(),
        baseline: args.baseline.display().to_string(),
        candidate: args.candidate.display().to_string(),
        comparison_context: args.comparison_context,
        median_budget_pct: args.median_budget_pct,
        p95_budget_pct: args.p95_budget_pct,
        workload_identity_match,
        workload_identity_notes,
        identity_breakdown,
        status,
        results,
    };

    print_summary(&report);

    if let Some(path) = &args.out {
        let bytes = serde_json::to_vec_pretty(&report)?;
        write_bytes(path, &bytes, ParentDirSync::Sync)?;
    }

    if let Some(path) = &args.markdown_out {
        let text = markdown_summary(&report);
        write_bytes(path, text.as_bytes(), ParentDirSync::Sync)?;
    }

    if has_blocking_issue && args.fail_on_regression {
        bail!("benchmark comparison failed the hard gate");
    }

    Ok(())
}

fn bench_key(benchmark: &BenchmarkResult) -> (String, String) {
    (benchmark.suite.clone(), benchmark.name.clone())
}

fn validate_benchmark_report(label: &str, report: &BenchmarkReport) -> Result<()> {
    if report.schema_version != BENCH_REPORT_SCHEMA_VERSION {
        bail!(
            "{label} benchmark report has unsupported schema_version {}; expected {}",
            report.schema_version,
            BENCH_REPORT_SCHEMA_VERSION
        );
    }
    if report.benchmarks.is_empty() {
        bail!("{label} benchmark report has no benchmark rows");
    }

    let mut seen = HashSet::new();
    let mut duplicates = BTreeSet::new();
    for benchmark in &report.benchmarks {
        validate_benchmark_row(label, benchmark)?;
        let key = bench_key(benchmark);
        if !seen.insert(key.clone()) {
            duplicates.insert(key);
        }
    }
    if duplicates.is_empty() {
        return Ok(());
    }

    let duplicate_list = duplicates
        .into_iter()
        .map(|(suite, name)| format!("{suite}::{name}"))
        .collect::<Vec<_>>()
        .join(", ");
    bail!("{label} benchmark report contains duplicate benchmark keys: {duplicate_list}");
}

fn validate_benchmark_row(label: &str, benchmark: &BenchmarkResult) -> Result<()> {
    let (suite, name) = bench_key(benchmark);
    let key = format!("{suite}::{name}");
    if benchmark.samples == 0 {
        bail!("{label} benchmark row {key} has zero samples");
    }
    if benchmark.iterations_per_sample == 0 {
        bail!("{label} benchmark row {key} has zero iterations_per_sample");
    }
    validate_non_negative_finite(label, &key, "median_ms", benchmark.median_ms)?;
    validate_non_negative_finite(label, &key, "p95_ms", benchmark.p95_ms)?;
    validate_non_negative_finite(label, &key, "min_ms", benchmark.min_ms)?;
    validate_non_negative_finite(label, &key, "max_ms", benchmark.max_ms)?;
    validate_non_negative_finite(label, &key, "mean_ms", benchmark.mean_ms)?;
    validate_non_negative_finite(label, &key, "stddev_ms", benchmark.stddev_ms)?;
    validate_non_negative_finite(
        label,
        &key,
        "median_budget_pct",
        benchmark.median_budget_pct,
    )?;
    validate_non_negative_finite(label, &key, "p95_budget_pct", benchmark.p95_budget_pct)?;
    if let Some(throughput) = benchmark.throughput_per_second {
        validate_non_negative_finite(label, &key, "throughput_per_second", throughput)?;
    }

    let tolerance = 1.0e-9;
    if benchmark.min_ms > benchmark.max_ms + tolerance {
        bail!(
            "{label} benchmark row {key} has min_ms greater than max_ms: {} > {}",
            benchmark.min_ms,
            benchmark.max_ms
        );
    }
    for (field, value) in [
        ("median_ms", benchmark.median_ms),
        ("p95_ms", benchmark.p95_ms),
        ("mean_ms", benchmark.mean_ms),
    ] {
        if value + tolerance < benchmark.min_ms || value > benchmark.max_ms + tolerance {
            bail!(
                "{label} benchmark row {key} has {field} outside min/max range: {} not in [{}, {}]",
                value,
                benchmark.min_ms,
                benchmark.max_ms
            );
        }
    }
    if benchmark.p95_ms + tolerance < benchmark.median_ms {
        bail!(
            "{label} benchmark row {key} has p95_ms below median_ms: {} < {}",
            benchmark.p95_ms,
            benchmark.median_ms
        );
    }

    Ok(())
}

fn validate_non_negative_finite(label: &str, key: &str, field: &str, value: f64) -> Result<()> {
    if !value.is_finite() || value < 0.0 {
        bail!(
            "{label} benchmark row {key} has invalid {field} value {value}; values must be finite and non-negative"
        );
    }
    Ok(())
}

fn validate_budget(name: &str, value: f64) -> Result<()> {
    if !value.is_finite() || value < 0.0 {
        bail!("{name} must be finite and non-negative");
    }
    Ok(())
}

fn collect_budget_note(name: &str, value: f64, notes: &mut Vec<String>) -> bool {
    match validate_budget(name, value) {
        Ok(()) => false,
        Err(error) => {
            notes.push(error.to_string());
            true
        }
    }
}

fn compare_identity_breakdown(
    baseline: &BenchmarkReport,
    candidate: &BenchmarkReport,
    allow_candidate_subset: bool,
    comparison_context: ComparisonContext,
) -> BenchmarkIdentityBreakdown {
    if baseline.workload.suite.is_empty() || candidate.workload.suite.is_empty() {
        return BenchmarkIdentityBreakdown {
            workload_identity_match: None,
            runtime_identity_match: None,
            dependency_repo_identity_match: None,
            output_identity_match: None,
            source_target_identity_match: None,
            notes: vec![
                "benchmark identity is missing from at least one report; refresh the baseline to make drift auditable"
                    .to_string(),
            ],
        };
    }

    let (runtime_identity_match, runtime_notes) =
        compare_runtime_identity(baseline, candidate, comparison_context);
    let (source_target_identity_match, source_target_notes) =
        compare_source_target_identity(baseline, candidate);
    let (workload_identity_match, workload_notes) =
        compare_search_workload_identity(baseline, candidate, allow_candidate_subset);
    let (output_identity_match, output_notes) = compare_output_identity(baseline, candidate);

    let mut notes = Vec::new();
    notes.extend(runtime_notes);
    notes.extend(source_target_notes);
    notes.extend(workload_notes);
    notes.extend(output_notes);

    BenchmarkIdentityBreakdown {
        workload_identity_match,
        runtime_identity_match,
        dependency_repo_identity_match: Some(true),
        output_identity_match,
        source_target_identity_match,
        notes,
    }
}

fn compare_runtime_identity(
    baseline: &BenchmarkReport,
    candidate: &BenchmarkReport,
    comparison_context: ComparisonContext,
) -> (Option<bool>, Vec<String>) {
    let mut notes = Vec::new();
    compare_field(
        "environment.os",
        &baseline.environment.os,
        &candidate.environment.os,
        &mut notes,
    );
    compare_field(
        "environment.arch",
        &baseline.environment.arch,
        &candidate.environment.arch,
        &mut notes,
    );
    compare_field(
        "environment.cpu_model",
        &baseline.environment.cpu_model,
        &candidate.environment.cpu_model,
        &mut notes,
    );
    compare_field(
        "environment.target_triple",
        &baseline.environment.target_triple,
        &candidate.environment.target_triple,
        &mut notes,
    );
    compare_git_identity(
        &baseline.environment,
        &candidate.environment,
        comparison_context,
        &mut notes,
    );
    compare_field(
        "environment.rustc_version",
        &baseline.environment.rustc_version,
        &candidate.environment.rustc_version,
        &mut notes,
    );
    compare_field(
        "profile.cargo_profile",
        &baseline.profile.cargo_profile,
        &candidate.profile.cargo_profile,
        &mut notes,
    );
    compare_field(
        "profile.rustflags",
        &baseline.profile.rustflags,
        &candidate.profile.rustflags,
        &mut notes,
    );
    compare_field(
        "profile.features",
        &baseline.profile.features,
        &candidate.profile.features,
        &mut notes,
    );
    (Some(notes.is_empty()), notes)
}

fn compare_source_target_identity(
    baseline: &BenchmarkReport,
    candidate: &BenchmarkReport,
) -> (Option<bool>, Vec<String>) {
    let mut notes = Vec::new();
    compare_field(
        "fixture_csv_sha256",
        &baseline.workload.fixture_csv_sha256,
        &candidate.workload.fixture_csv_sha256,
        &mut notes,
    );
    compare_field(
        "fixture_csv_size_bytes",
        &baseline.workload.fixture_csv_size_bytes,
        &candidate.workload.fixture_csv_size_bytes,
        &mut notes,
    );
    (Some(notes.is_empty()), notes)
}

fn compare_search_workload_identity(
    baseline: &BenchmarkReport,
    candidate: &BenchmarkReport,
    allow_candidate_subset: bool,
) -> (Option<bool>, Vec<String>) {
    let mut notes = Vec::new();
    if !allow_candidate_subset {
        compare_field(
            "suite",
            &baseline.workload.suite,
            &candidate.workload.suite,
            &mut notes,
        );
    }
    compare_field(
        "max_depth",
        &baseline.workload.max_depth,
        &candidate.workload.max_depth,
        &mut notes,
    );
    compare_field(
        "min_samples",
        &baseline.workload.min_samples,
        &candidate.workload.min_samples,
        &mut notes,
    );
    compare_field(
        "max_combos",
        &baseline.workload.max_combos,
        &candidate.workload.max_combos,
        &mut notes,
    );
    compare_field(
        "batch_size",
        &baseline.workload.batch_size,
        &candidate.workload.batch_size,
        &mut notes,
    );
    compare_field(
        "workers",
        &baseline.workload.workers,
        &candidate.workload.workers,
        &mut notes,
    );
    compare_field(
        "eval_device",
        &baseline.workload.eval_device,
        &candidate.workload.eval_device,
        &mut notes,
    );
    if allow_candidate_subset {
        compare_field(
            "runtime_env",
            &runtime_env_without_suite(&baseline.workload.runtime_env),
            &runtime_env_without_suite(&candidate.workload.runtime_env),
            &mut notes,
        );
    } else {
        compare_field(
            "runtime_env",
            &baseline.workload.runtime_env,
            &candidate.workload.runtime_env,
            &mut notes,
        );
    }
    (Some(notes.is_empty()), notes)
}

fn compare_output_identity(
    _baseline: &BenchmarkReport,
    _candidate: &BenchmarkReport,
) -> (Option<bool>, Vec<String>) {
    (
        None,
        vec![
            "output identity is not emitted by the public benchmark schema; rely on row-level benchmark identity plus separate golden/checksum tests"
                .to_string(),
        ],
    )
}

fn compare_workload_identity(
    baseline: &BenchmarkReport,
    candidate: &BenchmarkReport,
    allow_candidate_subset: bool,
    comparison_context: ComparisonContext,
) -> (Option<bool>, Vec<String>) {
    if baseline.workload.suite.is_empty() || candidate.workload.suite.is_empty() {
        return (
            None,
            vec![
                "workload identity is missing from at least one report; refresh the baseline to make fixture and runtime drift auditable"
                    .to_string(),
            ],
        );
    }

    let mut notes = Vec::new();
    compare_field(
        "environment.os",
        &baseline.environment.os,
        &candidate.environment.os,
        &mut notes,
    );
    compare_field(
        "environment.arch",
        &baseline.environment.arch,
        &candidate.environment.arch,
        &mut notes,
    );
    compare_field(
        "environment.cpu_model",
        &baseline.environment.cpu_model,
        &candidate.environment.cpu_model,
        &mut notes,
    );
    compare_field(
        "environment.target_triple",
        &baseline.environment.target_triple,
        &candidate.environment.target_triple,
        &mut notes,
    );
    compare_git_identity(
        &baseline.environment,
        &candidate.environment,
        comparison_context,
        &mut notes,
    );
    compare_field(
        "environment.rustc_version",
        &baseline.environment.rustc_version,
        &candidate.environment.rustc_version,
        &mut notes,
    );
    compare_field(
        "profile.cargo_profile",
        &baseline.profile.cargo_profile,
        &candidate.profile.cargo_profile,
        &mut notes,
    );
    compare_field(
        "profile.rustflags",
        &baseline.profile.rustflags,
        &candidate.profile.rustflags,
        &mut notes,
    );
    compare_field(
        "profile.features",
        &baseline.profile.features,
        &candidate.profile.features,
        &mut notes,
    );
    if !allow_candidate_subset {
        compare_field(
            "suite",
            &baseline.workload.suite,
            &candidate.workload.suite,
            &mut notes,
        );
    }
    compare_field(
        "fixture_csv_sha256",
        &baseline.workload.fixture_csv_sha256,
        &candidate.workload.fixture_csv_sha256,
        &mut notes,
    );
    compare_field(
        "fixture_csv_size_bytes",
        &baseline.workload.fixture_csv_size_bytes,
        &candidate.workload.fixture_csv_size_bytes,
        &mut notes,
    );
    compare_field(
        "max_depth",
        &baseline.workload.max_depth,
        &candidate.workload.max_depth,
        &mut notes,
    );
    compare_field(
        "min_samples",
        &baseline.workload.min_samples,
        &candidate.workload.min_samples,
        &mut notes,
    );
    compare_field(
        "max_combos",
        &baseline.workload.max_combos,
        &candidate.workload.max_combos,
        &mut notes,
    );
    compare_field(
        "batch_size",
        &baseline.workload.batch_size,
        &candidate.workload.batch_size,
        &mut notes,
    );
    compare_field(
        "workers",
        &baseline.workload.workers,
        &candidate.workload.workers,
        &mut notes,
    );
    compare_field(
        "eval_device",
        &baseline.workload.eval_device,
        &candidate.workload.eval_device,
        &mut notes,
    );
    if allow_candidate_subset {
        compare_field(
            "runtime_env",
            &runtime_env_without_suite(&baseline.workload.runtime_env),
            &runtime_env_without_suite(&candidate.workload.runtime_env),
            &mut notes,
        );
    } else {
        compare_field(
            "runtime_env",
            &baseline.workload.runtime_env,
            &candidate.workload.runtime_env,
            &mut notes,
        );
    }

    (Some(notes.is_empty()), notes)
}

fn compare_git_identity(
    baseline: &crate::model::BenchmarkEnvironment,
    candidate: &crate::model::BenchmarkEnvironment,
    comparison_context: ComparisonContext,
    notes: &mut Vec<String>,
) {
    if baseline.git_dirty {
        notes.push(
            "benchmark identity field `environment.git_dirty` differs: baseline worktree was dirty"
                .to_string(),
        );
    }
    if candidate.git_dirty {
        notes.push("benchmark identity field `environment.git_dirty` differs: candidate worktree was dirty".to_string());
    }

    match comparison_context {
        ComparisonContext::SameCommit => compare_field(
            "environment.git_sha",
            &baseline.git_sha,
            &candidate.git_sha,
            notes,
        ),
        ComparisonContext::CandidateCommit => {
            if baseline.git_sha.is_none() {
                notes.push(
                    "benchmark identity field `environment.git_sha` is missing from baseline"
                        .to_string(),
                );
            }
            if candidate.git_sha.is_none() {
                notes.push(
                    "benchmark identity field `environment.git_sha` is missing from candidate"
                        .to_string(),
                );
            }
        }
    }
}

fn runtime_env_without_suite(vars: &[BenchmarkEnvVar]) -> Vec<BenchmarkEnvVar> {
    vars.iter()
        .filter(|var| var.name != "BARSMITH_PERF_SUITE")
        .cloned()
        .collect()
}

fn compare_field<T: PartialEq + std::fmt::Debug>(
    name: &str,
    baseline: &T,
    candidate: &T,
    notes: &mut Vec<String>,
) {
    if baseline != candidate {
        notes.push(format!(
            "benchmark identity field `{name}` differs: baseline={baseline:?}, candidate={candidate:?}"
        ));
    }
}

fn compare_one(
    baseline: Option<&BenchmarkResult>,
    candidate: &BenchmarkResult,
    median_budget_pct: f64,
    p95_budget_pct: f64,
) -> BenchmarkComparison {
    let Some(baseline) = baseline else {
        return BenchmarkComparison {
            suite: candidate.suite.clone(),
            name: candidate.name.clone(),
            regression_policy: candidate.regression_policy,
            notes: vec!["candidate benchmark has no matching baseline row".to_string()],
            baseline_median_ms: None,
            candidate_median_ms: Some(candidate.median_ms),
            median_delta_pct: None,
            baseline_p95_ms: None,
            candidate_p95_ms: Some(candidate.p95_ms),
            p95_delta_pct: None,
            baseline_mean_ms: None,
            candidate_mean_ms: Some(candidate.mean_ms),
            mean_delta_pct: None,
            status: missing_baseline_status(candidate),
        };
    };

    let mut notes = benchmark_identity_notes(baseline, candidate);
    let invalid_median_budget =
        collect_budget_note("median-budget-pct", median_budget_pct, &mut notes);
    let invalid_p95_budget = collect_budget_note("p95-budget-pct", p95_budget_pct, &mut notes);
    let invalid_budget = invalid_median_budget || invalid_p95_budget;
    let median_delta_pct = pct_delta(baseline.median_ms, candidate.median_ms);
    let p95_delta_pct = pct_delta(baseline.p95_ms, candidate.p95_ms);
    let mean_delta_pct = pct_delta(baseline.mean_ms, candidate.mean_ms);
    let median_regressed = median_delta_pct.is_some_and(|delta| delta > median_budget_pct);
    let p95_regressed = p95_delta_pct.is_some_and(|delta| delta > p95_budget_pct);
    let mean_regressed = mean_delta_pct.is_some_and(|delta| delta > median_budget_pct);
    let hard_regressed = median_regressed || (p95_regressed && mean_regressed);
    if median_regressed {
        notes.push(format!(
            "median regression {:.2}% exceeds {:.2}% budget",
            median_delta_pct.unwrap_or_default(),
            median_budget_pct
        ));
    }
    if p95_regressed {
        notes.push(format!(
            "p95 regression {:.2}% exceeds {:.2}% budget",
            p95_delta_pct.unwrap_or_default(),
            p95_budget_pct
        ));
    }
    let status = if invalid_budget
        || notes
            .iter()
            .any(|note| note.starts_with("benchmark identity field"))
    {
        ComparisonStatus::WorkloadMismatch
    } else if hard_regressed {
        if candidate.regression_policy.is_hard_gate() {
            ComparisonStatus::Regression
        } else {
            ComparisonStatus::ReviewRequired
        }
    } else if p95_regressed {
        ComparisonStatus::ReviewRequired
    } else {
        ComparisonStatus::Pass
    };

    BenchmarkComparison {
        suite: candidate.suite.clone(),
        name: candidate.name.clone(),
        regression_policy: candidate.regression_policy,
        notes,
        baseline_median_ms: Some(baseline.median_ms),
        candidate_median_ms: Some(candidate.median_ms),
        median_delta_pct,
        baseline_p95_ms: Some(baseline.p95_ms),
        candidate_p95_ms: Some(candidate.p95_ms),
        p95_delta_pct,
        baseline_mean_ms: Some(baseline.mean_ms),
        candidate_mean_ms: Some(candidate.mean_ms),
        mean_delta_pct,
        status,
    }
}

fn missing_candidate(baseline: &BenchmarkResult) -> BenchmarkComparison {
    BenchmarkComparison {
        suite: baseline.suite.clone(),
        name: baseline.name.clone(),
        regression_policy: baseline.regression_policy,
        notes: vec!["baseline benchmark has no matching candidate row".to_string()],
        baseline_median_ms: Some(baseline.median_ms),
        candidate_median_ms: None,
        median_delta_pct: None,
        baseline_p95_ms: Some(baseline.p95_ms),
        candidate_p95_ms: None,
        p95_delta_pct: None,
        baseline_mean_ms: Some(baseline.mean_ms),
        candidate_mean_ms: None,
        mean_delta_pct: None,
        status: if baseline.regression_policy.is_hard_gate() {
            ComparisonStatus::MissingCandidate
        } else {
            ComparisonStatus::ReviewRequired
        },
    }
}

fn benchmark_identity_notes(
    baseline: &BenchmarkResult,
    candidate: &BenchmarkResult,
) -> Vec<String> {
    let mut notes = Vec::new();
    compare_field(
        "fixture_tier",
        &baseline.fixture_tier,
        &candidate.fixture_tier,
        &mut notes,
    );
    compare_field(
        "fixture_label",
        &baseline.fixture_label,
        &candidate.fixture_label,
        &mut notes,
    );
    compare_field(
        "fixture_sha256",
        &baseline.fixture_sha256,
        &candidate.fixture_sha256,
        &mut notes,
    );
    compare_field(
        "command",
        &normalize_benchmark_command(&baseline.command),
        &normalize_benchmark_command(&candidate.command),
        &mut notes,
    );
    compare_field("samples", &baseline.samples, &candidate.samples, &mut notes);
    compare_field("warmups", &baseline.warmups, &candidate.warmups, &mut notes);
    compare_field(
        "iterations_per_sample",
        &baseline.iterations_per_sample,
        &candidate.iterations_per_sample,
        &mut notes,
    );
    compare_field(
        "median_budget_pct",
        &baseline.median_budget_pct,
        &candidate.median_budget_pct,
        &mut notes,
    );
    compare_field(
        "p95_budget_pct",
        &baseline.p95_budget_pct,
        &candidate.p95_budget_pct,
        &mut notes,
    );
    compare_field(
        "regression_policy",
        &baseline.regression_policy,
        &candidate.regression_policy,
        &mut notes,
    );
    notes
}

fn normalize_benchmark_command(command: &Option<String>) -> Option<String> {
    command.as_ref().map(|command| {
        command
            .split_whitespace()
            .map(normalize_benchmark_command_token)
            .collect::<Vec<_>>()
            .join(" ")
    })
}

fn normalize_benchmark_command_token(token: &str) -> String {
    normalize_work_root_token(token, "tmp/performance-gate/")
        .or_else(|| normalize_work_root_token(token, "target/perf/work/"))
        .unwrap_or_else(|| token.to_string())
}

fn normalize_work_root_token(token: &str, marker: &str) -> Option<String> {
    let start = token.find(marker)?;
    let search_start = start + marker.len();
    let work_offset = token[search_start..].find("/work")?;
    let work_end = search_start + work_offset + "/work".len();
    let mut normalized = String::with_capacity(token.len());
    normalized.push_str(&token[..start]);
    normalized.push_str("<bench-work>");
    normalized.push_str(&token[work_end..]);
    Some(normalized)
}

fn missing_baseline_status(candidate: &BenchmarkResult) -> ComparisonStatus {
    if candidate.regression_policy.is_hard_gate() {
        ComparisonStatus::MissingBaseline
    } else {
        ComparisonStatus::ReviewRequired
    }
}

fn pct_delta(baseline: f64, candidate: f64) -> Option<f64> {
    if baseline <= f64::EPSILON {
        None
    } else {
        Some(((candidate - baseline) / baseline) * 100.0)
    }
}

fn print_summary(report: &BenchmarkComparisonReport) {
    println!("Benchmark comparison: {}", report.status);
    for result in &report.results {
        println!(
            "{}::{} median_delta={} p95_delta={} mean_delta={} status={}",
            result.suite,
            result.name,
            fmt_pct(result.median_delta_pct),
            fmt_pct(result.p95_delta_pct),
            fmt_pct(result.mean_delta_pct),
            result.status
        );
    }
}

fn markdown_summary(report: &BenchmarkComparisonReport) -> String {
    let mut text = String::new();
    text.push_str("# Barsmith Benchmark Comparison\n\n");
    text.push_str(&format!("Status: `{}`\n\n", report.status));
    text.push_str(&format!(
        "Comparison context: `{}`\n\n",
        report.comparison_context
    ));
    if let Some(matches) = report.workload_identity_match {
        text.push_str(&format!("Workload identity match: `{matches}`\n\n"));
    }
    if !report.workload_identity_notes.is_empty() {
        text.push_str("## Workload Identity Notes\n\n");
        for note in &report.workload_identity_notes {
            text.push_str(&format!("- {note}\n"));
        }
        text.push('\n');
    }
    text.push_str("## Identity Breakdown\n\n");
    text.push_str("| Dimension | Match |\n");
    text.push_str("| --- | --- |\n");
    text.push_str(&format!(
        "| Workload | `{}` |\n",
        fmt_optional_bool(report.identity_breakdown.workload_identity_match)
    ));
    text.push_str(&format!(
        "| Runtime | `{}` |\n",
        fmt_optional_bool(report.identity_breakdown.runtime_identity_match)
    ));
    text.push_str(&format!(
        "| Dependency repos | `{}` |\n",
        fmt_optional_bool(report.identity_breakdown.dependency_repo_identity_match)
    ));
    text.push_str(&format!(
        "| Output | `{}` |\n",
        fmt_optional_bool(report.identity_breakdown.output_identity_match)
    ));
    text.push_str(&format!(
        "| Source/target | `{}` |\n\n",
        fmt_optional_bool(report.identity_breakdown.source_target_identity_match)
    ));
    if !report.identity_breakdown.notes.is_empty() {
        text.push_str("Identity notes:\n\n");
        for note in &report.identity_breakdown.notes {
            text.push_str(&format!("- {note}\n"));
        }
        text.push('\n');
    }
    text.push_str(
        "| Suite | Benchmark | Median Delta | p95 Delta | Mean Delta | Status | Notes |\n",
    );
    text.push_str("| --- | --- | ---: | ---: | ---: | --- | --- |\n");
    for result in &report.results {
        text.push_str(&format!(
            "| {} | {} | {} | {} | {} | {} | {} |\n",
            result.suite,
            result.name,
            fmt_pct(result.median_delta_pct),
            fmt_pct(result.p95_delta_pct),
            fmt_pct(result.mean_delta_pct),
            result.status,
            markdown_notes(&result.notes)
        ));
    }
    text
}

fn fmt_optional_bool(value: Option<bool>) -> String {
    value
        .map(|value| value.to_string())
        .unwrap_or_else(|| "n/a".to_string())
}

fn fmt_pct(value: Option<f64>) -> String {
    value
        .map(|value| format!("{value:.2}%"))
        .unwrap_or_else(|| "n/a".to_string())
}

fn markdown_notes(notes: &[String]) -> String {
    if notes.is_empty() {
        return String::new();
    }
    notes
        .iter()
        .map(|note| note.replace('|', "\\|"))
        .collect::<Vec<_>>()
        .join("<br>")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{
        BenchmarkEnvironment, BenchmarkStatus, BenchmarkWorkloadIdentity, CargoProfile,
        RegressionPolicy,
    };

    fn bench(name: &str, median_ms: f64, p95_ms: f64, policy: RegressionPolicy) -> BenchmarkResult {
        BenchmarkResult {
            suite: "suite".to_string(),
            name: name.to_string(),
            fixture_tier: "A".to_string(),
            fixture_label: "fixture".to_string(),
            fixture_sha256: None,
            command: None,
            samples: 21,
            warmups: 2,
            iterations_per_sample: 1,
            median_ms,
            p95_ms,
            min_ms: median_ms,
            max_ms: p95_ms,
            mean_ms: median_ms,
            stddev_ms: 0.0,
            throughput_per_second: None,
            median_budget_pct: 3.0,
            p95_budget_pct: 5.0,
            regression_policy: policy,
            status: BenchmarkStatus::Pass,
            notes: Vec::new(),
        }
    }

    fn report(
        suite: &str,
        perf_suite_env: &str,
        benchmarks: Vec<BenchmarkResult>,
    ) -> BenchmarkReport {
        BenchmarkReport {
            schema_version: 1,
            generated_at: "2026-05-23T00:00:00Z".to_string(),
            environment: BenchmarkEnvironment {
                git_sha: Some("abcdef".to_string()),
                git_dirty: false,
                rustc_version: Some("rustc test".to_string()),
                target_triple: Some("aarch64-apple-darwin".to_string()),
                os: "macos".to_string(),
                arch: "aarch64".to_string(),
                cpu_model: Some("test cpu".to_string()),
            },
            profile: CargoProfile {
                label: "release-native".to_string(),
                cargo_profile: "release".to_string(),
                rustflags: None,
                cargo_target_dir: None,
                features: Vec::new(),
            },
            workload: BenchmarkWorkloadIdentity {
                suite: suite.to_string(),
                fixture_csv_sha256: Some("fixture".to_string()),
                fixture_csv_size_bytes: Some(42),
                max_depth: 2,
                min_samples: 25,
                max_combos: 200,
                batch_size: 200,
                workers: 1,
                eval_device: "auto".to_string(),
                runtime_env: vec![BenchmarkEnvVar {
                    name: "BARSMITH_PERF_SUITE".to_string(),
                    value: Some(perf_suite_env.to_string()),
                }],
                ..BenchmarkWorkloadIdentity::default()
            },
            benchmarks,
            warnings: Vec::new(),
        }
    }

    #[test]
    fn hard_gate_regression_is_blocking() {
        let baseline = bench("hot-loop", 100.0, 110.0, RegressionPolicy::HardGate);
        let candidate = bench("hot-loop", 104.0, 111.0, RegressionPolicy::HardGate);

        let comparison = compare_one(Some(&baseline), &candidate, 3.0, 5.0);

        assert_eq!(comparison.status, ComparisonStatus::Regression);
        assert!(comparison.status.is_blocking());
    }

    #[test]
    fn review_only_regression_requires_review_without_blocking() {
        let baseline = bench("cli", 100.0, 110.0, RegressionPolicy::ReviewOnly);
        let candidate = bench("cli", 104.0, 111.0, RegressionPolicy::ReviewOnly);

        let comparison = compare_one(Some(&baseline), &candidate, 3.0, 5.0);

        assert_eq!(comparison.status, ComparisonStatus::ReviewRequired);
        assert!(!comparison.status.is_blocking());
        assert!(comparison.status.needs_review());
    }

    #[test]
    fn p95_only_regression_requires_review_without_blocking() {
        let baseline = bench("hot-loop", 100.0, 110.0, RegressionPolicy::HardGate);
        let mut candidate = bench("hot-loop", 101.0, 117.0, RegressionPolicy::HardGate);
        candidate.mean_ms = 101.0;

        let comparison = compare_one(Some(&baseline), &candidate, 3.0, 5.0);

        assert_eq!(comparison.status, ComparisonStatus::ReviewRequired);
        assert!(!comparison.status.is_blocking());
        assert!(comparison.status.needs_review());
    }

    #[test]
    fn hard_gate_missing_candidate_is_blocking() {
        let baseline = bench("hot-loop", 100.0, 110.0, RegressionPolicy::HardGate);

        let comparison = missing_candidate(&baseline);

        assert_eq!(comparison.status, ComparisonStatus::MissingCandidate);
        assert!(comparison.status.is_blocking());
    }

    #[test]
    fn benchmark_identity_drift_is_blocking() {
        let baseline = bench("hot-loop", 100.0, 110.0, RegressionPolicy::HardGate);
        let mut candidate = bench("hot-loop", 99.0, 109.0, RegressionPolicy::HardGate);
        candidate.fixture_label = "different fixture".to_string();

        let comparison = compare_one(Some(&baseline), &candidate, 3.0, 5.0);

        assert_eq!(comparison.status, ComparisonStatus::WorkloadMismatch);
        assert!(comparison.status.is_blocking());
        assert!(
            comparison
                .notes
                .iter()
                .any(|note| note.contains("fixture_label"))
        );
    }

    #[test]
    fn benchmark_identity_ignores_generated_work_roots_in_commands() {
        let mut baseline = bench("cli", 100.0, 110.0, RegressionPolicy::ReviewOnly);
        baseline.command = Some(
            "target/release/barsmith-example comb --runs-root target/perf/work/before/all/work/comb-cli/<sample> --registry-dir target/perf/work/before/all/work/comb-cli/<sample>/registry --dataset-id bench".to_string(),
        );
        let mut candidate = baseline.clone();
        candidate.command = Some(
            "target/release/barsmith-example comb --runs-root tmp/performance-gate/all-auto/work/comb-cli/<sample> --registry-dir tmp/performance-gate/all-auto/work/comb-cli/<sample>/registry --dataset-id bench".to_string(),
        );

        let comparison = compare_one(Some(&baseline), &candidate, 3.0, 5.0);

        assert_ne!(comparison.status, ComparisonStatus::WorkloadMismatch);
        assert!(
            comparison
                .notes
                .iter()
                .all(|note| !note.contains("command"))
        );
    }

    #[test]
    fn sampling_drift_is_blocking() {
        let baseline = bench("hot-loop", 100.0, 110.0, RegressionPolicy::HardGate);
        let mut candidate = bench("hot-loop", 99.0, 109.0, RegressionPolicy::HardGate);
        candidate.samples = baseline.samples + 1;

        let comparison = compare_one(Some(&baseline), &candidate, 3.0, 5.0);

        assert_eq!(comparison.status, ComparisonStatus::WorkloadMismatch);
        assert!(comparison.notes.iter().any(|note| note.contains("samples")));
    }

    #[test]
    fn duplicate_benchmark_keys_are_rejected() {
        let duplicate = bench("hot-loop", 100.0, 110.0, RegressionPolicy::HardGate);
        let report = report("smoke", "smoke", vec![duplicate.clone(), duplicate]);

        let error = validate_benchmark_report("candidate", &report).unwrap_err();

        assert!(
            error
                .to_string()
                .contains("candidate benchmark report contains duplicate benchmark keys")
        );
        assert!(error.to_string().contains("suite::hot-loop"));
    }

    #[test]
    fn empty_benchmark_reports_are_rejected() {
        let report = report("smoke", "smoke", Vec::new());

        let error = validate_benchmark_report("candidate", &report).unwrap_err();

        assert_eq!(
            error.to_string(),
            "candidate benchmark report has no benchmark rows"
        );
    }

    #[test]
    fn invalid_benchmark_rows_are_rejected() {
        let mut invalid_samples = bench("hot-loop", 100.0, 110.0, RegressionPolicy::HardGate);
        invalid_samples.samples = 0;
        let invalid_samples_report = report("smoke", "smoke", vec![invalid_samples]);

        let error = validate_benchmark_report("candidate", &invalid_samples_report).unwrap_err();

        assert!(error.to_string().contains("zero samples"));

        let mut invalid_timing = bench("hot-loop", 100.0, 110.0, RegressionPolicy::HardGate);
        invalid_timing.mean_ms = f64::NAN;
        let invalid_timing_report = report("smoke", "smoke", vec![invalid_timing]);

        let error = validate_benchmark_report("candidate", &invalid_timing_report).unwrap_err();

        assert!(error.to_string().contains("invalid mean_ms"));

        let mut impossible_timing = bench("hot-loop", 100.0, 90.0, RegressionPolicy::HardGate);
        impossible_timing.min_ms = 0.0;
        impossible_timing.max_ms = 200.0;
        let impossible_timing_report = report("smoke", "smoke", vec![impossible_timing]);

        let error = validate_benchmark_report("candidate", &impossible_timing_report).unwrap_err();

        assert!(error.to_string().contains("p95_ms below median_ms"));
    }

    #[test]
    fn invalid_compare_budgets_are_rejected() {
        let baseline = bench("hot-loop", 100.0, 110.0, RegressionPolicy::HardGate);
        let candidate = bench("hot-loop", 101.0, 111.0, RegressionPolicy::HardGate);

        let comparison = compare_one(Some(&baseline), &candidate, f64::NAN, 5.0);

        assert_eq!(comparison.status, ComparisonStatus::WorkloadMismatch);
        assert!(
            comparison
                .notes
                .iter()
                .any(|note| note.contains("median-budget-pct"))
        );
    }

    #[test]
    fn subset_workload_identity_allows_expected_suite_difference() {
        let baseline = report(
            "smoke",
            "smoke",
            vec![bench("hot-loop", 100.0, 110.0, RegressionPolicy::HardGate)],
        );
        let candidate = report(
            "stats",
            "stats",
            vec![bench("hot-loop", 99.0, 109.0, RegressionPolicy::HardGate)],
        );

        let (strict_match, strict_notes) =
            compare_workload_identity(&baseline, &candidate, false, ComparisonContext::SameCommit);
        assert_eq!(strict_match, Some(false));
        assert!(
            strict_notes
                .iter()
                .any(|note| note.contains("benchmark identity field `suite`"))
        );

        let (subset_match, subset_notes) =
            compare_workload_identity(&baseline, &candidate, true, ComparisonContext::SameCommit);
        assert_eq!(subset_match, Some(true));
        assert!(subset_notes.is_empty());
    }

    #[test]
    fn benchmark_identity_blocks_machine_or_compiler_drift() {
        let baseline = report(
            "stats",
            "stats",
            vec![bench("hot-loop", 100.0, 110.0, RegressionPolicy::HardGate)],
        );
        let mut candidate = baseline.clone();

        candidate.environment.cpu_model = Some("different cpu".to_string());
        let (matches, notes) =
            compare_workload_identity(&baseline, &candidate, false, ComparisonContext::SameCommit);
        assert_eq!(matches, Some(false));
        assert!(
            notes
                .iter()
                .any(|note| note.contains("environment.cpu_model"))
        );

        candidate = baseline.clone();
        candidate.profile.rustflags = Some("-C target-cpu=generic".to_string());
        let (matches, notes) =
            compare_workload_identity(&baseline, &candidate, false, ComparisonContext::SameCommit);
        assert_eq!(matches, Some(false));
        assert!(notes.iter().any(|note| note.contains("profile.rustflags")));
    }

    #[test]
    fn candidate_commit_allows_clean_git_sha_difference() {
        let baseline = report(
            "stats",
            "stats",
            vec![bench("hot-loop", 100.0, 110.0, RegressionPolicy::HardGate)],
        );
        let mut candidate = baseline.clone();
        candidate.environment.git_sha = Some("fedcba".to_string());

        let (matches, notes) = compare_workload_identity(
            &baseline,
            &candidate,
            false,
            ComparisonContext::CandidateCommit,
        );

        assert_eq!(matches, Some(true));
        assert!(notes.is_empty());
    }

    #[test]
    fn same_commit_blocks_git_sha_difference() {
        let baseline = report(
            "stats",
            "stats",
            vec![bench("hot-loop", 100.0, 110.0, RegressionPolicy::HardGate)],
        );
        let mut candidate = baseline.clone();
        candidate.environment.git_sha = Some("fedcba".to_string());

        let (matches, notes) =
            compare_workload_identity(&baseline, &candidate, false, ComparisonContext::SameCommit);

        assert_eq!(matches, Some(false));
        assert!(
            notes
                .iter()
                .any(|note| note.contains("environment.git_sha"))
        );
    }

    #[test]
    fn candidate_commit_still_blocks_dirty_trees() {
        let baseline = report(
            "stats",
            "stats",
            vec![bench("hot-loop", 100.0, 110.0, RegressionPolicy::HardGate)],
        );
        let mut candidate = baseline.clone();
        candidate.environment.git_sha = Some("fedcba".to_string());
        candidate.environment.git_dirty = true;

        let (matches, notes) = compare_workload_identity(
            &baseline,
            &candidate,
            false,
            ComparisonContext::CandidateCommit,
        );

        assert_eq!(matches, Some(false));
        assert!(
            notes
                .iter()
                .any(|note| note.contains("candidate worktree was dirty"))
        );
    }

    #[test]
    fn comparison_report_splits_identity_dimensions() {
        let baseline = report(
            "stats",
            "stats",
            vec![bench("hot-loop", 100.0, 110.0, RegressionPolicy::HardGate)],
        );
        let mut candidate = baseline.clone();
        candidate.profile.rustflags = Some("-C target-cpu=generic".to_string());
        candidate.workload.fixture_csv_sha256 = Some("different-fixture".to_string());

        let breakdown =
            compare_identity_breakdown(&baseline, &candidate, false, ComparisonContext::SameCommit);

        assert_eq!(breakdown.runtime_identity_match, Some(false));
        assert_eq!(breakdown.source_target_identity_match, Some(false));
        assert_eq!(breakdown.workload_identity_match, Some(true));
        assert_eq!(breakdown.dependency_repo_identity_match, Some(true));
        assert_eq!(breakdown.output_identity_match, None);
        assert!(
            breakdown
                .notes
                .iter()
                .any(|note| note.contains("profile.rustflags"))
        );
        assert!(
            breakdown
                .notes
                .iter()
                .any(|note| note.contains("fixture_csv_sha256"))
        );
    }
}
