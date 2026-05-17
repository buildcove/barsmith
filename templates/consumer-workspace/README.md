# Consumer Workspace Template

This template shows how to build a Barsmith wrapper without editing framework
crates.

It includes:

- `my-barsmith`: wrapper binary,
- `my-barsmith-targets`: target registry crate,
- a custom indicator: `gap_from_previous_close_pct`,
- a custom numeric feature: `user_gap_from_prev_close_pct`,
- a custom boolean feature: `user_large_gap_up`,
- target-local feature policy and smoke tests.

The checked-in template uses local path dependencies so it can be tested from a
Barsmith checkout. Replace those paths with GitHub tags for reproducible
consumer installs.
