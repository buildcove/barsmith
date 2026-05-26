use std::path::Path;

use crate::targets::registry::{TargetMetadata, TargetRegistry, attach_target};
use crate::targets::{FeatureFrame, TargetFrame};
use anyhow::{Context, Result, anyhow};
use polars::prelude::*;
use polars_io::prelude::CsvReadOptions;
use tracing::warn;

#[cfg(feature = "bench-api")]
mod bench;
mod hashing;
mod prepare;

#[cfg(feature = "bench-api")]
pub use bench::benchmark_atr_bracket_checksum;
pub use prepare::{
    PrepareDatasetOptions, prepare_dataset, prepare_dataset_with_options,
    prepare_dataset_with_options_and_registry,
};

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

    fn validate_searchable_feature_contract(
        &self,
        feature_spec: crate::targets::registry::TargetFeatureSpec,
    ) -> Result<()> {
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

    fn drop_rows_with_nan_in_core(
        &mut self,
        feature_spec: crate::targets::registry::TargetFeatureSpec,
    ) -> Result<()> {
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

    fn attach_targets(
        &mut self,
        config: &barsmith_core::Config,
        registry: TargetRegistry,
    ) -> Result<()> {
        let mut target_frame = TargetFrame::new(&mut self.frame);
        attach_target(&mut target_frame, config, registry)
    }
}

#[cfg(test)]
mod tests;
