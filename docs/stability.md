# Stability

Barsmith is unstable until the public API and output schemas settle.

Stable within a pinned Git tag:

- CLI parsing for documented public commands.
- Standard run folder shape.
- Public target id `atr_tp_atr_stop`.
- Prepared dataset columns documented in `data-contract.md`.

Allowed to change before a stable release:

- Feature ranges.
- Registry schema fields.
- Benchmark suite composition.
- Internal crate APIs.
- Private extension API shape.

Pin release tags for reproducibility. Do not build production evidence from
moving branches.
