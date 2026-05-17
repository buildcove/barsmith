# Indicators

Barsmith framework crates do not ship trading indicators.

That boundary keeps the public repository strategy-neutral and makes extension
ownership explicit:

- public examples may include educational indicator code under `example/**`;
- private wrappers keep proprietary indicators in their own repository;
- third-party users keep indicators in their own wrapper or indicator crates.

The recommended implementation style is still performance-aware Rust:

- compute from slices, not row-by-row DataFrame calls;
- allocate once per output column during preparation;
- keep validation at the feature-block boundary;
- avoid dynamic dispatch inside indicator loops;
- document only domain intent or non-obvious invariants.

The framework can expose target-neutral helpers when they are not trading
indicators, but search signals belong to the target wrapper that owns them.
