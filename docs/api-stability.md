# API Stability

Barsmith is pre-1.0. Pin GitHub tags for reproducible installs.

## Stable Within A Tag

- CLI behavior documented for public commands.
- Standard run folder layout.
- Prepared dataset semantics written by a target wrapper.
- Extension entrypoints used by the public example and consumer template.

## Experimental

- `barsmith-target-kit` extension structs and helper APIs.
- Feature-range JSON schema details.
- Benchmark suite composition.
- Public example feature choices.

## Internal

- Search internals, storage internals, batch sizing, and private helper modules.
- Public example indicators and feature blocks.

Breaking changes before a stable release must update `CHANGELOG.md`,
`docs/migration.md`, and the consumer template when the extension workflow is
affected.
