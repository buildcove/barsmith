use barsmith_core::progress::{
    COMB_PROGRESS_SCHEMA_VERSION, format_progress_event_status, read_last_progress_event,
};
use serde_json::Value;
use tempfile::tempdir;

const FIXTURE: &str = include_str!("fixtures/comb_progress_v1.jsonl");

#[test]
fn comb_progress_v1_fixture_is_parseable_and_monotonic() {
    let mut previous_elapsed = None;
    let mut events = Vec::new();

    for line in FIXTURE.lines().filter(|line| !line.trim().is_empty()) {
        let event: Value = serde_json::from_str(line).expect("valid progress JSONL fixture line");
        assert_eq!(event["schema_version"], COMB_PROGRESS_SCHEMA_VERSION);
        assert!(event["timestamp"].as_str().unwrap().contains('T'));
        assert_eq!(event["source_id"], "bars");
        assert_eq!(event["target_id"], "atr_tp_atr_stop");
        assert_eq!(event["dataset_id"], "fixture_dataset");
        assert_eq!(event["run_id"], "fixture_run");

        let elapsed = event["elapsed_ms"].as_u64().expect("elapsed_ms is numeric");
        if let Some(previous) = previous_elapsed {
            assert!(elapsed >= previous, "progress elapsed_ms must be monotonic");
        }
        previous_elapsed = Some(elapsed);
        events.push(event);
    }

    let event_names = events
        .iter()
        .map(|event| event["event"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        event_names,
        [
            "evaluation_started",
            "batch_started",
            "batch_completed",
            "summary_written",
            "evaluation_completed"
        ]
    );
}

#[test]
fn progress_status_formatter_accepts_checked_in_fixture() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("logs/run.jsonl");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, FIXTURE).unwrap();

    let event = read_last_progress_event(&path).unwrap();
    let status = format_progress_event_status(&event);

    assert!(status.contains("source=bars"));
    assert!(status.contains("target=atr_tp_atr_stop"));
    assert!(status.contains("dataset=fixture_dataset"));
    assert!(status.contains("event=evaluation_completed"));
    assert!(status.contains("committed_offset=5"));
}
