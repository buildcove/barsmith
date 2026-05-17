use barsmith_example_targets::atr_tp_atr_stop::features::FEATURE_SPEC;
use barsmith_target_kit::features::FeatureCatalog;

#[test]
fn atr_example_boolean_catalog_is_the_public_demo_surface() {
    let names = FeatureCatalog::boolean_names(FEATURE_SPEC);

    assert_eq!(
        names,
        &[
            "is_hammer",
            "is_shooting_star",
            "bullish_engulfing",
            "bearish_engulfing"
        ]
    );
}
