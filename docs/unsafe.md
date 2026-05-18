# Unsafe Rust

Barsmith keeps first-party unsafe code narrow and documented.

| Path | Why unsafe exists | Review rule |
| --- | --- | --- |
| `crates/barsmith-core/src/bitset.rs` | AArch64 NEON bitset scanning under the `simd-eval` feature. | Keep a scalar fallback and benchmark both paths after changes. |
| `crates/barsmith/src/main.rs` | `libc::getppid()` for ancestor-process logging. | Logging failure must not affect evaluation. |

No first-party unsafe code should be added without documenting the invariant,
fallback, tests, and benchmark evidence in this file.

The GPU count-first backend uses `wgpu` and `bytemuck` but does not add
first-party `unsafe` blocks. Any future direct Metal or platform-specific GPU
backend must be added to the table above with its safety invariant and CPU
parity test before it is enabled.
