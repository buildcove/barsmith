//! Public bars workflow facade.
//!
//! This crate is the stable entrypoint for OHLCV wrapper binaries. It delegates
//! to the current shared CLI implementation while keeping wrapper crates
//! decoupled from the internal package layout.

pub use barsmith::{run_public, run_with_registry, version_line};
pub use barsmith_sdk as sdk;

pub fn run() -> anyhow::Result<()> {
    run_public()
}
