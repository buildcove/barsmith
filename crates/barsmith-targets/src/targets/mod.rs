pub(crate) mod common;
pub mod registry;

#[path = "atr_tp_atr_stop/mod.rs"]
pub(crate) mod atr_tp_atr_stop;

pub use common::attach::{TargetFrame, TargetTuple};
