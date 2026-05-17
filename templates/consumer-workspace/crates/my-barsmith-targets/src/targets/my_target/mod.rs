use anyhow::Result;
use barsmith_core::{Config, Direction};
use barsmith_target_kit::{TargetFrame, TargetMetadata};

use crate::features::custom_blocks::CUSTOM_FEATURE_BLOCKS;

pub mod features;

pub const ID: &str = "my_target";
const FEATURE_RANGES_JSON: &str = include_str!("feature_ranges.json");

pub const METADATA: TargetMetadata = TargetMetadata::new(
    ID,
    true,
    None,
    FEATURE_RANGES_JSON,
    features::FEATURE_SPEC,
    CUSTOM_FEATURE_BLOCKS,
    attach,
);

fn attach(frame: &mut TargetFrame<'_>, config: &Config) -> Result<()> {
    let close = frame.column_with_nans("close")?;
    let gap = frame.column_with_nans("user_gap_from_prev_close_pct")?;
    let len = close.len().min(gap.len());
    let long: Vec<bool> = gap
        .iter()
        .take(len)
        .map(|value| value.is_finite() && *value > 0.0)
        .collect();
    let short: Vec<bool> = gap
        .iter()
        .take(len)
        .map(|value| value.is_finite() && *value < 0.0)
        .collect();
    let rr_long = long
        .iter()
        .map(|matched| if *matched { 1.0 } else { -1.0 })
        .collect();
    let rr_short = short
        .iter()
        .map(|matched| if *matched { 1.0 } else { -1.0 })
        .collect();
    let exit_i: Vec<Option<usize>> = (0..len)
        .map(|idx| (idx + 1 < len).then_some(idx + 1))
        .collect();

    frame.write_basic_target(
        ID,
        config.direction,
        (
            long,
            short,
            rr_long,
            rr_short,
            exit_i.clone(),
            match config.direction {
                Direction::Long => vec![None; len],
                _ => exit_i,
            },
        ),
    )
}

