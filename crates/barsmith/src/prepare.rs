use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow};
use barsmith_core::{Config, artifact_io};
use barsmith_sdk::{
    FeatureFrame, PUBLIC_TARGET_REGISTRY, TargetFeatureSpec, TargetFrame, TargetMetadata,
    TargetRegistry,
};
use polars::prelude::*;
use polars_io::prelude::CsvReadOptions;
use tracing::{info, warn};

mod hashing;

use hashing::{
    sha256_dataframe_as_canonical_columns, sha256_dataframe_as_csv,
    sha256_existing_csv_canonical_columns, sha256_file,
};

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

struct FeatureEngineer {
    frame: DataFrame,
}

impl FeatureEngineer {
    fn from_csv(path: &Path) -> Result<Self> {
        let display_path = path.display().to_string();
        let mut df = CsvReadOptions::default()
            .with_infer_schema_length(Some(1024))
            .with_has_header(true)
            .with_ignore_errors(false)
            .try_into_reader_with_file_path(Some(path.to_path_buf()))
            .with_context(|| format!("Failed to initialize CSV reader for {display_path}"))?
            .finish()
            .with_context(|| "Unable to read CSV into DataFrame")?;

        const LEGACY_INDICATOR_COLUMNS: &[&str] = &["EMA 9", "SMA 200", "ADX", "ATR"];
        for name in LEGACY_INDICATOR_COLUMNS {
            if df.column(name).is_ok() {
                df = df
                    .drop(name)
                    .with_context(|| format!("Failed to drop legacy column {name}"))?;
            }
        }
        Ok(Self { frame: df })
    }

    fn data_frame_mut(&mut self) -> &mut DataFrame {
        &mut self.frame
    }

    fn compute_features_with_options(
        &mut self,
        drop_nan_rows_in_core: bool,
        metadata: &TargetMetadata,
    ) -> Result<()> {
        self.apply_feature_blocks(metadata)?;

        if drop_nan_rows_in_core {
            self.drop_rows_with_nan_in_core(metadata.feature_spec)?;
        }

        Ok(())
    }

    fn apply_feature_blocks(&mut self, metadata: &TargetMetadata) -> Result<()> {
        let mut frame = FeatureFrame::new(&mut self.frame);
        for block in metadata.feature_blocks {
            (block.compute)(&mut frame)
                .with_context(|| format!("Feature block '{}' failed", block.name))?;
            frame.validate_block_outputs(block)?;
        }
        self.validate_searchable_feature_contract(metadata.feature_spec)?;
        Ok(())
    }

    fn validate_searchable_feature_contract(&self, feature_spec: TargetFeatureSpec) -> Result<()> {
        let mut missing_boolean = Vec::new();
        let mut invalid_boolean = Vec::new();
        for &name in feature_spec.boolean_features {
            match self.frame.column(name) {
                Ok(series) if series.bool().is_ok() => {}
                Ok(_) => invalid_boolean.push(name),
                Err(_) => missing_boolean.push(name),
            }
        }

        let mut missing_numeric = Vec::new();
        let mut invalid_numeric = Vec::new();
        for name in feature_spec.searchable_numeric_feature_names() {
            match self.frame.column(name) {
                Ok(series) if series.cast(&DataType::Float64).is_ok() => {}
                Ok(_) => invalid_numeric.push(name),
                Err(_) => missing_numeric.push(name),
            }
        }

        if missing_boolean.is_empty()
            && invalid_boolean.is_empty()
            && missing_numeric.is_empty()
            && invalid_numeric.is_empty()
        {
            return Ok(());
        }

        Err(anyhow!(
            "Target feature contract is invalid. Missing boolean features: {:?}; non-boolean features: {:?}; missing numeric features: {:?}; non-numeric features: {:?}",
            missing_boolean,
            invalid_boolean,
            missing_numeric,
            invalid_numeric
        ))
    }

    fn drop_rows_with_nan_in_core(&mut self, feature_spec: TargetFeatureSpec) -> Result<()> {
        let height = self.frame.height();
        if height == 0 {
            return Ok(());
        }

        let mut core_cols: Vec<&str> = Vec::new();
        core_cols.extend_from_slice(feature_spec.continuous_features);
        core_cols.extend_from_slice(feature_spec.pairwise_base_numeric_features);
        core_cols.extend_from_slice(feature_spec.pairwise_extra_numeric_features);
        core_cols.sort();
        core_cols.dedup();

        let mut mask_opt: Option<BooleanChunked> = None;
        let mut skipped_all_nan: Vec<&str> = Vec::new();

        for name in core_cols {
            let series = match self.frame.column(name) {
                Ok(s) => s,
                Err(_) => continue,
            };
            let col = match series.f64() {
                Ok(c) => c,
                Err(_) => continue,
            };
            let col_mask = col.is_not_nan();
            if col_mask.sum().unwrap_or(0) == 0 {
                skipped_all_nan.push(name);
                continue;
            }
            mask_opt = Some(match mask_opt {
                None => col_mask,
                Some(prev) => prev & col_mask,
            });
        }

        if !skipped_all_nan.is_empty() {
            warn!(
                skipped = ?skipped_all_nan,
                "Skipping core numeric columns that are all NaN during NaN-drop"
            );
        }

        if let Some(mask) = mask_opt {
            if mask.sum().unwrap_or(0) == 0 {
                return Err(anyhow!(
                    "Dropping rows with NaNs in core indicator set would remove all rows. \
                    Dataset may be too short for overlapping warmups; \
                    for tests or diagnostics, call prepare_dataset_with_options with drop_nan_rows_in_core=false."
                ));
            }
            self.frame = self
                .frame
                .filter(&mask)
                .with_context(|| "Failed to drop rows with NaNs in core indicator set")?;
        }

        Ok(())
    }

    fn attach_targets(&mut self, config: &Config, registry: TargetRegistry) -> Result<()> {
        let mut target_frame = TargetFrame::new(&mut self.frame);
        registry.attach_target(&mut target_frame, config)
    }
}
