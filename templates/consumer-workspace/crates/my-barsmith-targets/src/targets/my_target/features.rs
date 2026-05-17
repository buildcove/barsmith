use barsmith_target_kit::TargetFeatureSpec;

pub const FEATURE_SPEC: TargetFeatureSpec = TargetFeatureSpec::new(
    "custom boolean feature",
    "custom numeric feature",
    &["user_large_gap_up"],
    &["user_gap_from_prev_close_pct"],
    &["close"],
    &["user_gap_from_prev_close_pct"],
    &[],
);

