pub mod common;
pub mod registry;

use anyhow::{Context, Result, anyhow};
pub use common::attach::{TargetFrame, TargetTuple};
use polars::prelude::*;

use self::registry::FeatureBlock;

pub struct FeatureFrame<'a> {
    frame: &'a mut DataFrame,
}

impl<'a> FeatureFrame<'a> {
    pub fn new(frame: &'a mut DataFrame) -> Self {
        Self { frame }
    }

    pub fn height(&self) -> usize {
        self.frame.height()
    }

    pub fn f64_column(&self, name: &str) -> Result<Vec<f64>> {
        let series = self
            .frame
            .column(name)
            .with_context(|| format!("Missing required column {name}"))?;
        Ok(series
            .f64()
            .with_context(|| format!("Column {name} must be float"))?
            .into_iter()
            .map(|value| value.unwrap_or(f64::NAN))
            .collect())
    }

    pub fn bool_column(&self, name: &str) -> Result<Vec<bool>> {
        let series = self
            .frame
            .column(name)
            .with_context(|| format!("Missing required column {name}"))?;
        Ok(series
            .bool()
            .with_context(|| format!("Column {name} must be boolean"))?
            .into_iter()
            .map(|value| value.unwrap_or(false))
            .collect())
    }

    pub fn add_numeric_feature(&mut self, name: &'static str, values: Vec<f64>) -> Result<()> {
        self.validate_new_column(name, values.len())?;
        let series = Series::new(name.into(), values);
        self.frame
            .with_column(series.into())
            .with_context(|| format!("Failed to insert numeric feature {name}"))?;
        Ok(())
    }

    pub fn add_boolean_feature(&mut self, name: &'static str, values: Vec<bool>) -> Result<()> {
        self.validate_new_column(name, values.len())?;
        let series = Series::new(name.into(), values);
        self.frame
            .with_column(series.into())
            .with_context(|| format!("Failed to insert boolean feature {name}"))?;
        Ok(())
    }

    pub fn validate_block_outputs(&self, block: &FeatureBlock) -> Result<()> {
        for output in block.outputs {
            let column = self.frame.column(output).with_context(|| {
                format!(
                    "Feature block '{}' declared output '{}' but did not write it",
                    block.name, output
                )
            })?;
            if column.len() != self.height() {
                return Err(anyhow!(
                    "Feature block '{}' wrote '{}' with {} rows, expected {}",
                    block.name,
                    output,
                    column.len(),
                    self.height()
                ));
            }
        }
        Ok(())
    }

    fn validate_new_column(&self, name: &str, len: usize) -> Result<()> {
        if self.frame.column(name).is_ok() {
            return Err(anyhow!(
                "Feature column '{name}' already exists. Rename the feature or remove the duplicate block."
            ));
        }
        let expected = self.height();
        if len != expected {
            return Err(anyhow!(
                "Feature column '{name}' has {len} rows, expected {expected}"
            ));
        }
        Ok(())
    }
}
