use std::ffi::OsString;
use std::path::PathBuf;

use anyhow::Result;
use barsmith_core::comb::CombRunLocator;
use barsmith_core::progress::{format_progress_event_status, read_last_progress_event};
use clap::{Parser, ValueEnum};

#[derive(Debug, Parser)]
#[command(name = "barsmith comb progress")]
#[command(about = "Read the last persisted comb progress event without mutating run artifacts")]
struct CombProgressCommand {
    #[arg(long = "runs-root", default_value = "runs/artifacts")]
    runs_root: PathBuf,
    #[arg(long, value_enum, default_value_t = CombProgressSource::Bars)]
    source: CombProgressSource,
    #[arg(long)]
    target: String,
    #[arg(long, default_value = "long")]
    direction: String,
    #[arg(long = "dataset-id")]
    dataset_id: String,
    #[arg(long = "run-id")]
    run_id: String,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CombProgressSource {
    Bars,
}

pub(crate) fn is_comb_progress_invocation(args: &[OsString]) -> bool {
    args.get(1).is_some_and(|arg| arg == "comb") && args.get(2).is_some_and(|arg| arg == "progress")
}

pub(crate) fn run_from_args(args: &[OsString]) -> Result<()> {
    let command = CombProgressCommand::parse_from(
        std::iter::once(OsString::from("barsmith comb progress"))
            .chain(args.iter().skip(3).cloned()),
    );
    run(command)
}

fn run(command: CombProgressCommand) -> Result<()> {
    let event_path = CombRunLocator::legacy_bars(
        command.runs_root,
        command.target,
        command.direction,
        command.dataset_id,
        command.run_id,
    )
    .progress_jsonl_path();
    let event = read_last_progress_event(&event_path)?;
    println!("{}", format_progress_event_status(&event));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_comb_progress_before_main_clap_parser() {
        let args = vec![
            OsString::from("barsmith"),
            OsString::from("comb"),
            OsString::from("progress"),
        ];

        assert!(is_comb_progress_invocation(&args));
    }

    #[test]
    fn ignores_normal_comb_invocation() {
        let args = vec![
            OsString::from("barsmith"),
            OsString::from("comb"),
            OsString::from("--target"),
            OsString::from("atr_tp_atr_stop"),
        ];

        assert!(!is_comb_progress_invocation(&args));
    }
}
