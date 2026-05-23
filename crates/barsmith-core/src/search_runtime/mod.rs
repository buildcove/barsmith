//! Domain-neutral search primitives for adapters that need Barsmith's
//! deterministic combination ordering without futures-specific semantics.

mod catalog;
mod gpu;
mod mask;

pub use catalog::{RuntimePredicate, SearchCatalog};
pub use gpu::{
    RuntimeDeviceCount, RuntimeGpuBatchMetrics, RuntimeGpuCountBatch, RuntimeGpuCountFirstEngine,
};
pub use mask::{RuntimeBitsetMask, RuntimeIntersectionCount, RuntimeMaskSet};
