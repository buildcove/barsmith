mod catalog;
mod cli;
mod eval_formulas;
mod pipeline;
#[cfg(feature = "plotting")]
mod plot;
mod prepare;
mod progress_cmd;
mod protocol_cmd;
mod results;
mod select;
mod standard_output;
mod stats_detail;
mod target_semantics;

use std::fs::{File, OpenOptions};
use std::path::PathBuf;
use std::process::Command;

use anyhow::{Result, anyhow};
use barsmith_core::Config;
use barsmith_core::comb::infer_dataset_and_run_id_from_run_dir;
use barsmith_core::progress::{CombProgressEventWriter, CombProgressIdentity, CombProgressOffsets};
use barsmith_sdk::{PUBLIC_TARGET_REGISTRY, TargetRegistry};
pub use catalog::{FeatureCatalog, empty_target_output_catalog};
use cli::{Cli, Commands};
pub use pipeline::{
    CustomPipelineOptions, run_custom_pipeline, run_custom_pipeline_with_options,
    run_custom_pipeline_with_options_and_registry,
};
pub use prepare::{
    PrepareDatasetOptions, prepare_dataset, prepare_dataset_with_options,
    prepare_dataset_with_options_and_registry,
};
use tracing_appender::non_blocking;
use tracing_subscriber::{EnvFilter, prelude::*};

pub fn version_line() -> String {
    let sha = option_env!("BARSMITH_GIT_SHA").unwrap_or("unknown");
    let tag = option_env!("BARSMITH_GIT_TAG").unwrap_or("untagged");
    let dirty = option_env!("BARSMITH_GIT_DIRTY").unwrap_or("unknown");
    format!(
        "barsmith {} (git {sha}, tag {tag}, dirty {dirty})",
        env!("CARGO_PKG_VERSION")
    )
}

fn init_tracing(log_file: Option<PathBuf>) -> Result<()> {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));

    let stdout_layer = tracing_subscriber::fmt::layer().with_writer(std::io::stdout);

    if let Some(path) = log_file {
        let file = open_append_log(&path)?;
        let (non_blocking_writer, guard) = non_blocking(file);
        // Keep the non-blocking writer alive for the process lifetime.
        let _guard = Box::leak(Box::new(guard));
        let file_layer = tracing_subscriber::fmt::layer().with_writer(non_blocking_writer);
        tracing_subscriber::registry()
            .with(filter)
            .with(stdout_layer)
            .with(file_layer)
            .try_init()
            .map_err(|err| anyhow!("failed to initialize tracing: {err}"))
    } else {
        tracing_subscriber::registry()
            .with(filter)
            .with(stdout_layer)
            .try_init()
            .map_err(|err| anyhow!("failed to initialize tracing: {err}"))
    }
}

fn init_comb_tracing(primary_log_file: PathBuf, progress_log_file: PathBuf) -> Result<()> {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    let stdout_layer = tracing_subscriber::fmt::layer().with_writer(std::io::stdout);

    let primary_file = open_append_log(&primary_log_file)?;
    let (primary_writer, primary_guard) = non_blocking(primary_file);
    let _primary_guard = Box::leak(Box::new(primary_guard));
    let primary_layer = tracing_subscriber::fmt::layer().with_writer(primary_writer);

    let progress_file = open_append_log(&progress_log_file)?;
    let (progress_writer, progress_guard) = non_blocking(progress_file);
    let _progress_guard = Box::leak(Box::new(progress_guard));
    let progress_layer = tracing_subscriber::fmt::layer().with_writer(progress_writer);

    tracing_subscriber::registry()
        .with(filter)
        .with(stdout_layer)
        .with(primary_layer)
        .with(progress_layer)
        .try_init()
        .map_err(|err| anyhow!("failed to initialize tracing: {err}"))
}

fn open_append_log(path: &PathBuf) -> Result<File> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|err| anyhow!("failed to create log directory {parent:?}: {err}"))?;
    }
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|err| anyhow!("failed to open log file {path:?}: {err}"))
}

fn write_comb_run_failed_event(config: &Config, error: &anyhow::Error) {
    let (dataset_id, run_id) = infer_dataset_and_run_id_from_run_dir(&config.output_dir);
    let mut identity = CombProgressIdentity::new("bars", config.target.clone(), dataset_id, run_id);
    if let Some(catalog_hash) = config.catalog_hash.clone() {
        identity = identity.with_catalog_hash(catalog_hash);
    }
    let writer = CombProgressEventWriter::new(
        config.output_dir.join("logs").join("run.jsonl"),
        identity,
        std::time::Instant::now(),
    );
    if let Err(write_error) = writer.write_run_failed(
        "pipeline",
        error.to_string(),
        CombProgressOffsets::new(Some(config.resume_offset), Some(config.resume_offset), None),
    ) {
        tracing::warn!(
            ?write_error,
            "failed to persist comb run_failed progress event"
        );
    }
}

#[derive(Debug)]
struct ProcInfo {
    ppid: i32,
    command: String,
}

fn query_process(pid: i32) -> Option<ProcInfo> {
    let output = Command::new("ps")
        .args(["-ww", "-o", "ppid=", "-o", "command=", "-p"])
        .arg(pid.to_string())
        .output()
        .ok()?;

    if !output.status.success() {
        return None;
    }

    let raw = String::from_utf8_lossy(&output.stdout);
    let line = raw.lines().next()?.trim_start();
    if line.is_empty() {
        return None;
    }

    let ppid_token = line.split_whitespace().next()?;
    let ppid: i32 = ppid_token.parse().ok()?;
    let cmd_start = line.find(ppid_token)? + ppid_token.len();
    let command = line[cmd_start..].trim().to_string();

    Some(ProcInfo { ppid, command })
}

fn command_exe(command: &str) -> Option<&str> {
    command.split_whitespace().next()
}

fn command_exe_basename(command: &str) -> Option<&str> {
    let exe = command_exe(command)?;
    Some(exe.rsplit('/').next().unwrap_or(exe))
}

fn is_caffeinate_process(command: &str) -> bool {
    command_exe_basename(command) == Some("caffeinate")
}

fn is_cargo_process(command: &str) -> bool {
    command_exe_basename(command) == Some("cargo")
}

fn is_likely_shell(command: &str) -> bool {
    let Some(exe) = command.split_whitespace().next() else {
        return false;
    };
    exe.ends_with("/zsh")
        || exe.ends_with("/bash")
        || exe.ends_with("/sh")
        || exe.ends_with("/fish")
        || exe.ends_with("/dash")
        || exe == "zsh"
        || exe == "bash"
        || exe == "sh"
        || exe == "fish"
        || exe == "dash"
}

fn collect_ancestor_processes(max_depth: usize) -> Vec<ProcInfo> {
    let mut results = Vec::new();
    let mut pid = unsafe { libc::getppid() } as i32;
    for _ in 0..max_depth {
        if pid <= 1 {
            break;
        }
        let Some(info) = query_process(pid) else {
            break;
        };
        pid = info.ppid;
        let should_stop = is_likely_shell(&info.command);
        results.push(info);
        if should_stop {
            break;
        }
    }
    results
}

fn detect_launcher_command(ancestors: &[ProcInfo]) -> Option<&str> {
    ancestors
        .iter()
        .find(|info| {
            is_caffeinate_process(&info.command)
                && info.command.contains("cargo")
                && info.command.contains("barsmith")
        })
        .or_else(|| {
            ancestors.iter().find(|info| {
                is_cargo_process(&info.command)
                    && info.command.contains("barsmith")
                    && info.command.contains("run")
            })
        })
        .map(|info| info.command.as_str())
}

fn log_invocation(log_file: Option<&PathBuf>) {
    let cwd = std::env::current_dir().ok();
    let argv: Vec<String> = std::env::args_os()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    let ancestors = collect_ancestor_processes(6);

    tracing::info!("Starting Barsmith run");
    tracing::info!(
        version = %version_line(),
        cwd = ?cwd,
        log_file = ?log_file,
        argv = ?argv,
        "barsmith invoked"
    );
    tracing::info!("command_line={}", argv.join(" "));

    if let Ok(launcher) = std::env::var("BARSMITH_LAUNCHER_COMMAND") {
        tracing::info!("launcher_command={launcher}");
    } else if let Some(launcher) = detect_launcher_command(&ancestors) {
        tracing::info!("launcher_command={launcher}");
    }

    if argv.len() >= 2 {
        let package = argv
            .first()
            .and_then(|arg| {
                std::path::Path::new(arg)
                    .file_stem()
                    .and_then(|stem| stem.to_str())
            })
            .filter(|name| *name == "barsmith-example")
            .unwrap_or("barsmith");
        tracing::info!(
            "cargo_repro_command=cargo run --release -p {package} -- {}",
            argv[1..].join(" ")
        );
    }
}

pub fn run_public() -> Result<()> {
    run_with_registry(PUBLIC_TARGET_REGISTRY)
}

pub fn run_with_registry(registry: TargetRegistry) -> Result<()> {
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == "--version" || arg == "-V")
    {
        println!("{}", version_line());
        return Ok(());
    }

    let argv: Vec<std::ffi::OsString> = std::env::args_os().collect();
    if progress_cmd::is_comb_progress_invocation(&argv) {
        init_tracing(None)?;
        return progress_cmd::run_from_args(&argv);
    }

    let cli = Cli::parse();

    match cli.command {
        Commands::Comb(args) => {
            let output_plan = standard_output::resolve_comb_output(&args, &argv)?;
            let log_file = output_plan.output_dir.join("barsmith.log");
            let progress_log_file = output_plan.output_dir.join("logs").join("run.log");
            init_comb_tracing(log_file.clone(), progress_log_file)?;
            log_invocation(Some(&log_file));
            standard_output::write_start_files(&output_plan)?;

            let ack_source_change = args.ack_source_change;
            let config =
                args.into_config_with_registry(output_plan.output_dir.clone(), registry)?;
            tracing::info!(target = %config.target, "running strategy preparation");
            let run_result = run_custom_pipeline_with_options_and_registry(
                config.clone(),
                CustomPipelineOptions {
                    ack_source_change,
                    drop_nan_rows_in_core: true,
                },
                registry,
            );

            match run_result {
                Ok(()) => {
                    if let Err(error) = standard_output::write_closeout_files_with_registry(
                        &output_plan,
                        &config,
                        registry,
                    ) {
                        write_comb_run_failed_event(&config, &error);
                        return Err(error);
                    }
                    Ok(())
                }
                Err(error) => {
                    write_comb_run_failed_event(&config, &error);
                    Err(error)
                }
            }
        }
        Commands::EvalFormulas(mut args) => {
            let argv: Vec<std::ffi::OsString> = std::env::args_os().collect();
            let output_plan = standard_output::resolve_forward_output(&args, &argv)?;
            standard_output::apply_forward_output_defaults(&mut args, &output_plan);
            let log_file = Some(output_plan.output_dir.join("barsmith.log"));
            init_tracing(log_file.clone())?;
            log_invocation(log_file.as_ref());
            standard_output::write_start_files(&output_plan)?;

            let run_result = eval_formulas::run_with_registry(&args, registry);
            if let Ok(result) = run_result.as_ref() {
                standard_output::write_forward_closeout_files_with_registry(
                    &output_plan,
                    &args,
                    &result.report,
                    &result.written_files,
                    registry,
                )?;
            }

            run_result.map(|_| ())
        }
        Commands::Results(args) => {
            init_tracing(None)?;
            results::run(args, registry)
        }
        Commands::Protocol(command) => {
            init_tracing(None)?;
            protocol_cmd::run(command)
        }
        Commands::Select(command) => select::run_with_registry(command, registry),
    }
}
