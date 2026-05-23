# Runs

Barsmith standardizes output paths so long experiments are auditable and easy
to resume.

```text
runs/artifacts/comb/<target>/<direction>/<dataset-id>/<run-id>/
runs/registry/comb/<target>/<direction>/<dataset-id>/<run-id>.json
runs/artifacts/forward-test/<target>/<dataset-id>/<cutoff>/<run-id>/
runs/registry/forward-test/<target>/<dataset-id>/<cutoff>/<run-id>.json
```

Every run folder includes `barsmith.log`, `command.txt`, `command.json`,
`run_manifest.json`, `checksums.sha256`, and `reports/summary.md`.

## Resume

Resume is allowed when the manifest matches the CSV fingerprint and
resume-sensitive settings. Increasing `--max-depth` is safe because enumeration
is deterministic and extends the processed prefix. Changing target behavior,
feature policy, CSV content, sizing semantics, or filters requires a new
`--run-id` or `--force`.

Run manifests may outlive framework fields that were added later. When an old
manifest deserializes to the same identity after default values are applied,
Barsmith keeps the stored identity hash so DuckDB resume metadata continues to
line up with the existing run. A real semantic mismatch still fails closed.

## Run Policy

Source feature policy belongs in each target's `feature_policy.json`. That is
the default way to remove a feature from new searches.

Existing partial runs sometimes need a narrower policy so their enumeration
offset can continue to point at the same catalog. In that case, place a
hash-pinned active policy under the run folder:

```text
runs/artifacts/.../<run-id>/
  policies/
    active.json
    <policy-id>.policy.json
```

The active set is authoritative for that run only. Supported executable policy
today is `resume_safe_exclusion`: the source catalog may rehydrate a
hard-disabled feature for enumeration compatibility, while the evaluator skips
future combinations that reference it and result queries filter matching
formulas with the same parser used by formula replay.
The policy is bound to the run manifest's identity, CSV fingerprint, catalog
hash, target, and direction. A mismatch fails closed.

Policy JSON files are included in `checksums.sha256`. Comb closeout summaries
and Git-trackable registry records also list active policy IDs, excluded
features, and enumeration-compatibility features so later audits can explain
why a resumed run has fewer visible formulas than the raw catalog allows.

When reusing a folder, pass `--ack-source-change` if the prepared CSV needs to
be rewritten after an intentional source or feature-surface change.

## Audit Records

Full artifacts are ignored by Git. Public source may keep only synthetic
registry examples under `runs/registry/examples/`. Real registry records,
prepared CSVs, logs, Parquet, DuckDB, plots, and formulas belong in private
storage.

Run hygiene:

```bash
scripts/check_public_release_hygiene.sh
```
