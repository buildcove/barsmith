use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow};
use barsmith_core::{Config, artifact_io};
use polars::prelude::*;
use tracing::{info, warn};

use super::FeatureEngineer;
use super::hashing::{
    sha256_dataframe_as_canonical_columns, sha256_dataframe_as_csv,
    sha256_existing_csv_canonical_columns, sha256_file,
};
use crate::targets::registry::{PUBLIC_TARGET_REGISTRY, TargetRegistry};

pub struct PrepareDatasetOptions {
    pub drop_nan_rows_in_core: bool,
    pub ack_source_change: bool,
}

impl Default for PrepareDatasetOptions {
    fn default() -> Self {
        Self {
            drop_nan_rows_in_core: true,
            ack_source_change: false,
        }
    }
}

pub fn prepare_dataset(config: &Config) -> Result<PathBuf> {
    prepare_dataset_with_options(config, PrepareDatasetOptions::default())
}

pub fn prepare_dataset_with_options(
    config: &Config,
    options: PrepareDatasetOptions,
) -> Result<PathBuf> {
    prepare_dataset_with_options_and_registry(config, options, PUBLIC_TARGET_REGISTRY)
}

pub fn prepare_dataset_with_options_and_registry(
    config: &Config,
    options: PrepareDatasetOptions,
    registry: TargetRegistry,
) -> Result<PathBuf> {
    registry.ensure_supported_target(&config.target)?;
    let metadata = registry.metadata_for(&config.target).ok_or_else(|| {
        anyhow!(
            "unsupported target '{}' while preparing feature definitions",
            config.target
        )
    })?;
    fs::create_dir_all(&config.output_dir)
        .with_context(|| format!("Unable to create {}", config.output_dir.display()))?;
    let output_path = config.output_dir.join("barsmith_prepared.csv");
    let mut engineer = FeatureEngineer::from_csv(&config.input_csv)?;
    engineer.compute_features_with_options(options.drop_nan_rows_in_core, metadata)?;
    engineer.attach_targets(config, registry)?;

    if output_path.exists() {
        let old_hash = sha256_file(&output_path)?;
        let new_hash = sha256_dataframe_as_csv(engineer.data_frame_mut())?;
        if old_hash != new_hash {
            let old_canonical_hash = sha256_existing_csv_canonical_columns(&output_path)?;
            let new_canonical_hash =
                sha256_dataframe_as_canonical_columns(engineer.data_frame_mut())?;
            if old_canonical_hash == new_canonical_hash {
                info!(
                    existing_hash = %old_hash,
                    new_hash = %new_hash,
                    canonical_hash = %old_canonical_hash,
                    path = %output_path.display(),
                    "Prepared dataset columns changed order but values match; reusing existing barsmith_prepared.csv"
                );
                return Ok(output_path);
            }
            if !options.ack_source_change {
                return Err(anyhow!(
                    "Existing barsmith_prepared.csv differs from newly engineered dataframe.\n\
                     path: {}\n\
                     existing sha256: {}\n\
                     new sha256: {}\n\
                     existing canonical-column sha256: {}\n\
                     new canonical-column sha256: {}\n\
                     Rerun with --ack-source-change to overwrite and continue, or choose a fresh --run-id to preserve prior results.",
                    output_path.display(),
                    old_hash,
                    new_hash,
                    old_canonical_hash,
                    new_canonical_hash
                ));
            }
            warn!(
                existing_hash = %old_hash,
                new_hash = %new_hash,
                path = %output_path.display(),
                "Prepared dataset hash mismatch; overwriting because ack_source_change=true"
            );
        } else {
            let row_count = engineer.data_frame_mut().height();
            info!(
                rows = row_count,
                path = %output_path.display(),
                "Prepared dataset unchanged; reusing existing barsmith_prepared.csv"
            );
            return Ok(output_path);
        }
    }

    let row_count = engineer.data_frame_mut().height();
    write_prepared_dataset(&output_path, engineer.data_frame_mut())?;
    info!(
        rows = row_count,
        path = %output_path.display(),
        "Prepared engineered dataset written for combination run"
    );
    Ok(output_path)
}

fn write_prepared_dataset(output_path: &Path, data_frame: &mut DataFrame) -> Result<()> {
    artifact_io::write_file(
        output_path,
        artifact_io::ParentDirSync::Sync,
        |mut file, _tmp_path| {
            CsvWriter::new(&mut file)
                .include_header(true)
                .finish(data_frame)
                .with_context(|| "Failed to persist engineered dataset")?;
            Ok(file)
        },
    )
}
