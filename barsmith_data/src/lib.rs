//! Rust-native data maintenance tools for Barsmith.
//!
//! This crate owns market-data inspection, TradingView roll inference,
//! Databento validation, backadjustment, and safe dataset stitching. It stays
//! outside the evaluator hot path on purpose: generated CSVs and registry
//! artifacts are inputs to research runs, not runtime dependencies of the
//! combination search engine.

pub mod artifact;
pub mod backadjust;
pub mod cli;
pub mod contract;
pub mod csv_io;
pub mod dbn_io;
pub mod hybrid_tail;
pub mod manifest;
pub mod mismatch;
pub mod ohlcv;
pub mod parity;
pub mod report;
pub mod resample;
pub mod rolls;
pub mod stitch;
pub mod tv_extend;
pub mod validate;

pub use cli::{Cli, run};
