//! Domain-neutral search primitives for adapters that need Barsmith's
//! deterministic combination ordering without futures-specific semantics.

mod catalog;
mod mask;

pub use catalog::{RuntimePredicate, SearchCatalog};
pub use mask::{RuntimeBitsetMask, RuntimeIntersectionCount, RuntimeMaskSet};
