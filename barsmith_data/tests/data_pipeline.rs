use std::path::PathBuf;
use std::process::Command;

use chrono::Duration;

use barsmith_data::artifact::{data_run_paths, default_run_id, prepare_start_files};
use barsmith_data::csv_io::read_ohlcv_csv;
use barsmith_data::hybrid_tail::{validate_hybrid_tail_files, write_hybrid_tail_output};
use barsmith_data::mismatch::{collect_ohlcv_mismatch_details, write_ohlcv_mismatch_details_csv};
use barsmith_data::ohlcv::{TickPrice, TickSpec};
use barsmith_data::parity::validate_tv_backadjusted_parity;
use barsmith_data::resample::{Timeframe, resample_csv};
use barsmith_data::rolls::infer_tv_rolls;
use barsmith_data::stitch::{stitch_bars, validate_stitch};
use barsmith_data::tv_extend::{validate_tv_extension, write_tv_extension_output};
use barsmith_data::validate::ValidationStatus;

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join(name)
}

fn prefix_through_lines(bytes: &[u8], line_count: usize) -> Vec<u8> {
    let mut seen = 0;
    for (index, byte) in bytes.iter().enumerate() {
        if *byte == b'\n' {
            seen += 1;
            if seen == line_count {
                return bytes[..=index].to_vec();
            }
        }
    }
    bytes.to_vec()
}

#[test]
fn tick_price_rejects_non_tick_aligned_values() {
    let spec = TickSpec::parse("0.25").unwrap();
    assert_eq!(TickPrice::parse("100.25", spec).unwrap().0, 401);
    assert!(TickPrice::parse("100.10", spec).is_err());
}

#[test]
fn tv_roll_inference_finds_piecewise_constant_deltas() {
    let spec = TickSpec::parse("0.25").unwrap();
    let raw = read_ohlcv_csv(&fixture("tv_raw.csv"), spec).unwrap();
    let backadjusted = read_ohlcv_csv(&fixture("tv_backadjusted.csv"), spec).unwrap();
    let (schedule, report) = infer_tv_rolls(&raw, &backadjusted, spec, 0);

    assert!(report.status.is_pass());
    assert_eq!(schedule.segments.len(), 2);
    assert_eq!(schedule.segments[0].delta_ticks, 4);
    assert_eq!(schedule.segments[1].delta_ticks, 0);
}

#[test]
fn tv_roll_volume_mismatch_budget_is_diagnostic_only() {
    let spec = TickSpec::parse("0.25").unwrap();
    let raw = read_ohlcv_csv(&fixture("tv_raw.csv"), spec).unwrap();
    let mut backadjusted = read_ohlcv_csv(&fixture("tv_backadjusted.csv"), spec).unwrap();
    backadjusted[0].volume += 1;

    let (_, strict_report) = infer_tv_rolls(&raw, &backadjusted, spec, 0);
    assert_eq!(strict_report.status, ValidationStatus::Fail);

    let (_, diagnostic_report) = infer_tv_rolls(&raw, &backadjusted, spec, 1);
    assert_eq!(diagnostic_report.status, ValidationStatus::Warn);
}

#[test]
fn resample_uses_utc_thirty_minute_buckets() {
    let spec = TickSpec::parse("0.25").unwrap();
    let timeframe = Timeframe::parse("30m").unwrap();
    let bars = resample_csv(&fixture("contract_1m.csv"), spec, timeframe).unwrap();

    assert_eq!(bars.len(), 2);
    assert_eq!(bars[0].open.format(spec), "100");
    assert_eq!(bars[0].high.format(spec), "100.5");
    assert_eq!(bars[0].low.format(spec), "99.75");
    assert_eq!(bars[0].close.format(spec), "100.25");
    assert_eq!(bars[0].volume, 10);
}

#[test]
fn stitch_validation_requires_exact_overlap() {
    let spec = TickSpec::parse("0.25").unwrap();
    let raw = read_ohlcv_csv(&fixture("tv_raw.csv"), spec).unwrap();
    let mut incoming = raw[2..].to_vec();
    incoming[0].close = incoming[0].close.add_ticks(1);

    let validation = validate_stitch(
        "base.csv".into(),
        "base-hash".to_string(),
        &raw[..3],
        "incoming.csv".into(),
        "incoming-hash".to_string(),
        &incoming,
    );

    assert!(!validation.status.is_pass());
}

#[test]
fn stitch_overlap_findings_are_chronological() {
    let spec = TickSpec::parse("0.25").unwrap();
    let raw = read_ohlcv_csv(&fixture("tv_raw.csv"), spec).unwrap();
    let mut incoming = raw.clone();
    incoming[2].close = incoming[2].close.add_ticks(1);
    incoming[1].close = incoming[1].close.add_ticks(1);

    let validation = validate_stitch(
        "base.csv".into(),
        "base-hash".to_string(),
        &raw,
        "incoming.csv".into(),
        "incoming-hash".to_string(),
        &incoming,
    );
    let mismatch_timestamps = validation
        .report
        .findings
        .iter()
        .filter(|finding| finding.code == "overlap-mismatch")
        .filter_map(|finding| finding.timestamp)
        .collect::<Vec<_>>();

    assert_eq!(
        mismatch_timestamps,
        vec![raw[1].timestamp, raw[2].timestamp]
    );
}

#[test]
fn stitch_validation_requires_boundary_row_before_extension() {
    let spec = TickSpec::parse("0.25").unwrap();
    let raw = read_ohlcv_csv(&fixture("tv_raw.csv"), spec).unwrap();
    let incoming = vec![raw[0].clone(), raw[1].clone(), raw[3].clone()];

    let validation = validate_stitch(
        "base.csv".into(),
        "base-hash".to_string(),
        &raw[..3],
        "incoming.csv".into(),
        "incoming-hash".to_string(),
        &incoming,
    );

    assert_eq!(validation.status, ValidationStatus::Fail);
    assert!(
        validation
            .report
            .findings
            .iter()
            .any(|finding| finding.code == "boundary-not-validated")
    );
}

#[test]
fn tv_backadjusted_parity_keeps_databento_rows_authoritative() {
    let spec = TickSpec::parse("0.25").unwrap();
    let tv = read_ohlcv_csv(&fixture("tv_backadjusted.csv"), spec).unwrap();
    let mut candidate = tv[..3].to_vec();
    candidate[1].close = candidate[1].close.add_ticks(1);
    let mut candidate_extension = tv[3].clone();
    candidate_extension.timestamp += Duration::minutes(30);
    candidate.push(candidate_extension);

    let parity = validate_tv_backadjusted_parity(&candidate, &tv, 1, 0);

    assert_eq!(parity.summary.output_rows, candidate.len());
    assert_eq!(parity.summary.overlap_rows, 3);
    assert_eq!(parity.summary.price_mismatch_rows, 1);
    assert_eq!(parity.summary.tv_only_rows, 1);
    assert_eq!(parity.summary.candidate_only_outside_tv_range_rows, 1);
    assert_eq!(parity.bars, candidate);
    assert!(
        parity
            .report
            .findings
            .iter()
            .any(|finding| finding.code == "price-mismatch")
    );
    assert!(
        parity
            .report
            .findings
            .iter()
            .any(|finding| finding.code == "candidate-only-rows")
    );
}

#[test]
fn tv_backadjusted_parity_rejects_duplicate_tv_rows() {
    let spec = TickSpec::parse("0.25").unwrap();
    let tv = read_ohlcv_csv(&fixture("tv_backadjusted.csv"), spec).unwrap();
    let mut tv_with_duplicate = tv.clone();
    tv_with_duplicate.push(tv[0].clone());

    let parity = validate_tv_backadjusted_parity(&tv, &tv_with_duplicate, 0, 0);

    assert_eq!(parity.report.status, ValidationStatus::Fail);
    assert!(
        parity
            .report
            .findings
            .iter()
            .any(|finding| finding.code == "tv-duplicate-timestamps")
    );
}

#[test]
fn inspect_manifest_records_source_and_output() {
    let temp = tempfile::tempdir().unwrap();
    let input = fixture("tv_raw.csv");
    let runs_root = temp.path().join("artifacts");
    let registry_dir = temp.path().join("registry");
    let status = Command::new(env!("CARGO_BIN_EXE_barsmith_data"))
        .args([
            "inspect",
            "--input",
            input.to_str().unwrap(),
            "--dataset-id",
            "dataset",
            "--run-id",
            "inspect",
            "--runs-root",
            runs_root.to_str().unwrap(),
            "--registry-dir",
            registry_dir.to_str().unwrap(),
        ])
        .status()
        .unwrap();
    assert!(status.success());

    let manifest_path = temp
        .path()
        .join("artifacts/data/dataset/inspect/manifest.json");
    let manifest: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(manifest_path).unwrap()).unwrap();

    assert_eq!(manifest["sources"].as_array().unwrap().len(), 1);
    assert_eq!(manifest["outputs"][0], "inspect_report.json");
}

#[test]
fn tv_backadjusted_parity_writes_databento_candidate_bytes() {
    let temp = tempfile::tempdir().unwrap();
    let tv_backadjusted = temp.path().join("tv_backadjusted_extra.csv");
    let output = temp.path().join("databento_candidate.csv");
    let hybrid_output = temp.path().join("hybrid.csv");
    let runs_root = temp.path().join("artifacts");
    let registry_dir = temp.path().join("registry");
    let databento_dir = temp.path().join("databento/csv");
    std::fs::create_dir_all(&databento_dir).unwrap();
    std::fs::copy(
        fixture("contract_1m.csv"),
        databento_dir.join("ESH2024.csv"),
    )
    .unwrap();

    let mut tv_payload = String::new();
    for (index, line) in std::fs::read_to_string(fixture("tv_backadjusted.csv"))
        .unwrap()
        .lines()
        .enumerate()
    {
        tv_payload.push_str(line);
        tv_payload.push_str(if index == 0 { ",MA\n" } else { ",\n" });
    }
    std::fs::write(&tv_backadjusted, tv_payload.as_bytes()).unwrap();

    let status = Command::new(env!("CARGO_BIN_EXE_barsmith_data"))
        .args([
            "tv-rolls",
            "--raw",
            fixture("tv_raw.csv").to_str().unwrap(),
            "--backadjusted",
            tv_backadjusted.to_str().unwrap(),
            "--dataset-id",
            "fixture_tv",
            "--run-id",
            "infer",
            "--runs-root",
            runs_root.to_str().unwrap(),
            "--registry-dir",
            registry_dir.to_str().unwrap(),
        ])
        .status()
        .unwrap();
    assert!(status.success());

    let status = Command::new(env!("CARGO_BIN_EXE_barsmith_data"))
        .args([
            "validate-raw",
            "--tv-raw",
            fixture("tv_raw.csv").to_str().unwrap(),
            "--databento",
            databento_dir.to_str().unwrap(),
            "--tv-rolls",
            runs_root
                .join("data/fixture_tv/infer/tv_rolls.json")
                .to_str()
                .unwrap(),
            "--dataset-id",
            "fixture_tv",
            "--run-id",
            "validate",
            "--runs-root",
            runs_root.to_str().unwrap(),
            "--registry-dir",
            registry_dir.to_str().unwrap(),
        ])
        .status()
        .unwrap();
    assert!(status.success());

    let status = Command::new(env!("CARGO_BIN_EXE_barsmith_data"))
        .args([
            "backadjust-databento",
            "--databento",
            databento_dir.to_str().unwrap(),
            "--tv-rolls",
            runs_root
                .join("data/fixture_tv/infer/tv_rolls.json")
                .to_str()
                .unwrap(),
            "--contract-map",
            runs_root
                .join("data/fixture_tv/validate/contract_map.json")
                .to_str()
                .unwrap(),
            "--tv-backadjusted-parity",
            tv_backadjusted.to_str().unwrap(),
            "--output",
            output.to_str().unwrap(),
            "--dataset-id",
            "fixture_tv",
            "--run-id",
            "backadjust_parity",
            "--allow-prefix-price-mismatches",
            "0",
            "--allow-prefix-volume-mismatches",
            "0",
            "--runs-root",
            runs_root.to_str().unwrap(),
            "--registry-dir",
            registry_dir.to_str().unwrap(),
        ])
        .status()
        .unwrap();
    assert!(status.success());
    assert_ne!(
        std::fs::read(&output).unwrap(),
        std::fs::read(&tv_backadjusted).unwrap()
    );

    let candidate_rows = read_ohlcv_csv(&output, TickSpec::parse("0.25").unwrap()).unwrap();
    assert_eq!(candidate_rows.len(), 2);

    let parity_summary: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(
            runs_root.join("data/fixture_tv/backadjust_parity/tv_parity_summary.json"),
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(parity_summary["output_rows"], 2);
    assert_eq!(parity_summary["tv_rows"], 4);

    let status = Command::new(env!("CARGO_BIN_EXE_barsmith_data"))
        .args([
            "backadjust-databento",
            "--databento",
            databento_dir.to_str().unwrap(),
            "--tv-rolls",
            runs_root
                .join("data/fixture_tv/infer/tv_rolls.json")
                .to_str()
                .unwrap(),
            "--contract-map",
            runs_root
                .join("data/fixture_tv/validate/contract_map.json")
                .to_str()
                .unwrap(),
            "--tv-backadjusted-tail",
            tv_backadjusted.to_str().unwrap(),
            "--output",
            hybrid_output.to_str().unwrap(),
            "--dataset-id",
            "fixture_tv",
            "--run-id",
            "backadjust_tail",
            "--allow-prefix-price-mismatches",
            "0",
            "--allow-prefix-volume-mismatches",
            "0",
            "--runs-root",
            runs_root.to_str().unwrap(),
            "--registry-dir",
            registry_dir.to_str().unwrap(),
        ])
        .status()
        .unwrap();
    assert!(status.success());

    let hybrid_rows = read_ohlcv_csv(&hybrid_output, TickSpec::parse("0.25").unwrap()).unwrap();
    assert_eq!(hybrid_rows.len(), 4);

    let manifest: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(runs_root.join("data/fixture_tv/backadjust_tail/manifest.json"))
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        manifest["source_authority"],
        "databento-prefix-with-tradingview-tail"
    );
    assert_eq!(manifest["row_counts"]["databento_candidate"], 2);
    assert_eq!(manifest["row_counts"]["databento_prefix"], 2);
    assert_eq!(manifest["row_counts"]["tradingview_tail"], 2);
    assert_eq!(manifest["row_counts"]["output"], 4);
}

#[test]
fn tv_extend_write_preserves_base_bytes_and_appends_tradingview_records() {
    let temp = tempfile::tempdir().unwrap();
    let incoming = fixture("tv_backadjusted.csv");
    let base = temp.path().join("tv_base.csv");
    let output = temp.path().join("tv_extended.csv");
    let runs_root = temp.path().join("artifacts");
    let registry_dir = temp.path().join("registry");
    let incoming_bytes = std::fs::read(&incoming).unwrap();
    std::fs::write(&base, prefix_through_lines(&incoming_bytes, 4)).unwrap();

    let status = Command::new(env!("CARGO_BIN_EXE_barsmith_data"))
        .args([
            "tv-extend",
            "validate",
            "--base",
            base.to_str().unwrap(),
            "--incoming-tv-backadjusted",
            incoming.to_str().unwrap(),
            "--dataset-id",
            "fixture_tv",
            "--run-id",
            "validate",
            "--runs-root",
            runs_root.to_str().unwrap(),
            "--registry-dir",
            registry_dir.to_str().unwrap(),
        ])
        .status()
        .unwrap();
    assert!(status.success());

    let status = Command::new(env!("CARGO_BIN_EXE_barsmith_data"))
        .args([
            "tv-extend",
            "write",
            "--validation-report",
            runs_root
                .join("data/fixture_tv/validate/tv_extension_validation.json")
                .to_str()
                .unwrap(),
            "--output",
            output.to_str().unwrap(),
            "--dataset-id",
            "fixture_tv",
            "--run-id",
            "write",
            "--runs-root",
            runs_root.to_str().unwrap(),
            "--registry-dir",
            registry_dir.to_str().unwrap(),
        ])
        .status()
        .unwrap();
    assert!(status.success());

    let base_bytes = std::fs::read(&base).unwrap();
    let output_bytes = std::fs::read(&output).unwrap();
    assert!(output_bytes.starts_with(&base_bytes));
    assert_eq!(output_bytes, incoming_bytes);

    let plan: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(runs_root.join("data/fixture_tv/validate/tv_extension_plan.json"))
            .unwrap(),
    )
    .unwrap();
    assert_eq!(plan["append_rows"], 1);
    assert_eq!(plan["output_rows"], 4);

    let write_summary: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(
            runs_root.join("data/fixture_tv/write/tv_extension_write_summary.json"),
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(write_summary["base_prefix_matches"], true);
    assert_eq!(write_summary["append_rows"], 1);
}

#[test]
fn tv_extend_validation_rejects_overlap_mismatch() {
    let spec = TickSpec::parse("0.25").unwrap();
    let temp = tempfile::tempdir().unwrap();
    let incoming = fixture("tv_backadjusted.csv");
    let base = temp.path().join("tv_base_mismatch.csv");
    let incoming_bytes = std::fs::read(&incoming).unwrap();
    let mut base_payload = String::from_utf8(prefix_through_lines(&incoming_bytes, 3)).unwrap();
    base_payload = base_payload.replace("101.25,10", "101.50,10");
    std::fs::write(&base, base_payload).unwrap();

    let validation = validate_tv_extension(base, incoming, spec).unwrap();

    assert_eq!(validation.status, ValidationStatus::Fail);
    assert!(
        validation
            .report
            .findings
            .iter()
            .any(|finding| finding.code == "overlap-mismatch")
    );
}

#[test]
fn hybrid_tail_validation_requires_explicit_prefix_mismatch_budget() {
    let temp = tempfile::tempdir().unwrap();
    let spec = TickSpec::parse("0.25").unwrap();
    let candidate = temp.path().join("candidate.csv");
    let tv = temp.path().join("tv.csv");
    std::fs::write(
        &candidate,
        "timestamp,open,high,low,close,volume\n2024-01-01T00:00:00Z,101.25,101.50,100.75,101.25,10\n",
    )
    .unwrap();
    std::fs::write(
        &tv,
        "timestamp,open,high,low,close,volume\n2024-01-01T00:00:00Z,101.00,101.50,100.75,101.25,10\n2024-01-01T00:30:00Z,101.25,101.75,101.00,101.50,12\n",
    )
    .unwrap();

    let strict = validate_hybrid_tail_files(candidate.clone(), tv.clone(), spec, 0, 0).unwrap();
    assert_eq!(strict.status, ValidationStatus::Fail);
    assert!(
        strict
            .report
            .findings
            .iter()
            .any(|finding| finding.code == "price-mismatch-budget-exceeded")
    );

    let budgeted = validate_hybrid_tail_files(candidate.clone(), tv.clone(), spec, 1, 0).unwrap();
    assert!(budgeted.status.is_pass() || budgeted.status == ValidationStatus::Warn);
    assert_eq!(budgeted.plan.databento_prefix_rows, 1);
    assert_eq!(budgeted.plan.tv_tail_rows, 1);

    let candidate_rows = read_ohlcv_csv(&candidate, spec).unwrap();
    let tv_rows = read_ohlcv_csv(&tv, spec).unwrap();
    let details = collect_ohlcv_mismatch_details(
        &candidate_rows,
        &tv_rows,
        budgeted.plan.boundary_timestamp,
        spec,
    );
    assert_eq!(details.len(), 1);
    assert_eq!(details[0].mismatch_kind, "price");
    assert_eq!(details[0].candidate_open, "101.25");
    assert_eq!(details[0].reference_open, "101");

    let details_path = temp.path().join("mismatch_details.csv");
    write_ohlcv_mismatch_details_csv(&details_path, &[]).unwrap();
    let header = std::fs::read_to_string(details_path).unwrap();
    assert!(header.starts_with("timestamp,mismatch_kind,candidate_open"));
}

#[test]
fn hybrid_tail_write_uses_databento_prefix_and_tradingview_tail() {
    let temp = tempfile::tempdir().unwrap();
    let spec = TickSpec::parse("0.25").unwrap();
    let candidate = temp.path().join("candidate.csv");
    let tv = temp.path().join("tv.csv");
    let output = temp.path().join("hybrid.csv");
    std::fs::write(
        &candidate,
        "timestamp,open,high,low,close,volume\n2024-01-01T00:00:00Z,101.00,101.50,100.75,101.25,10\n2024-01-01T00:30:00Z,101.25,101.75,101.00,101.50,12\n",
    )
    .unwrap();
    std::fs::write(
        &tv,
        "timestamp,open,high,low,close,volume\n2024-01-01T00:00:00Z,101.00,101.50,100.75,101.25,10\n2024-01-01T00:30:00Z,101.25,101.75,101.00,101.50,12\n2024-01-01T01:00:00Z,101.00,101.25,100.75,101.00,9\n",
    )
    .unwrap();

    let validation = validate_hybrid_tail_files(candidate.clone(), tv, spec, 0, 0).unwrap();
    assert!(validation.status.is_pass());
    let summary = write_hybrid_tail_output(&validation, &output, false, spec).unwrap();

    assert_eq!(summary.databento_prefix_rows, 2);
    assert_eq!(summary.tv_tail_rows, 1);
    assert_eq!(summary.row_source_ranges.len(), 2);
    let rows = read_ohlcv_csv(&output, spec).unwrap();
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0].volume, 10);
    assert_eq!(rows[2].volume, 9);
}

#[test]
fn tv_extend_write_refuses_changed_sources() {
    let spec = TickSpec::parse("0.25").unwrap();
    let temp = tempfile::tempdir().unwrap();
    let incoming = temp.path().join("incoming.csv");
    let base = temp.path().join("base.csv");
    let output = temp.path().join("output.csv");
    let incoming_bytes = std::fs::read(fixture("tv_backadjusted.csv")).unwrap();
    std::fs::write(&incoming, &incoming_bytes).unwrap();
    std::fs::write(&base, prefix_through_lines(&incoming_bytes, 4)).unwrap();
    let validation = validate_tv_extension(base, incoming.clone(), spec).unwrap();
    assert!(validation.status.is_pass());

    std::fs::write(&incoming, prefix_through_lines(&incoming_bytes, 4)).unwrap();
    let result = write_tv_extension_output(&validation, &output, false);

    assert!(result.is_err());
}

#[test]
fn stitch_write_appends_only_post_base_rows() {
    let spec = TickSpec::parse("0.25").unwrap();
    let raw = read_ohlcv_csv(&fixture("tv_raw.csv"), spec).unwrap();
    let validation = validate_stitch(
        "base.csv".into(),
        "base-hash".to_string(),
        &raw[..3],
        "incoming.csv".into(),
        "incoming-hash".to_string(),
        &raw[1..],
    );

    assert!(validation.status.is_pass());
    assert_eq!(
        validation.plan.last_output_timestamp,
        Some(raw[3].timestamp)
    );
    let stitched = stitch_bars(&validation, &raw[..3], &raw[1..]).unwrap();
    assert_eq!(stitched.len(), 4);
    assert_eq!(stitched[3], raw[3]);
}

#[test]
fn data_runs_reject_path_unsafe_ids() {
    let temp = tempfile::tempdir().unwrap();
    let paths = data_run_paths(temp.path(), temp.path(), "../bad", "run");

    let result = prepare_start_files(&paths, "inspect", "../bad", "run", false, &[]);

    assert!(result.is_err());
}

#[test]
fn default_run_ids_are_path_safe() {
    let run_id = default_run_id("inspect");

    assert_eq!(run_id, run_id.to_ascii_lowercase());
    assert!(
        run_id
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' || ch == '.')
    );
}

#[test]
fn data_runs_refuse_unforced_artifact_reuse() {
    let temp = tempfile::tempdir().unwrap();
    let paths = data_run_paths(temp.path(), temp.path(), "dataset", "run");
    let argv = vec!["barsmith_data".to_string(), "inspect".to_string()];

    prepare_start_files(&paths, "inspect", "dataset", "run", false, &argv).unwrap();
    assert!(prepare_start_files(&paths, "inspect", "dataset", "run", false, &argv).is_err());

    let forced = prepare_start_files(&paths, "inspect", "dataset", "run", true, &argv).unwrap();
    assert!(forced.previous_artifact_sha256.is_some());
}
