pub use crate::targets::atr_tp_atr_stop::features::{
    BOOLEAN_FEATURES, BOOLEAN_NOTE, CONTINUOUS_FEATURES, CONTINUOUS_NOTE,
    PAIRWISE_BASE_NUMERIC_FEATURES, PAIRWISE_EXTRA_NUMERIC_FEATURES, PAIRWISE_NUMERIC_RULES,
    PairwiseRule,
};

pub(crate) fn pairwise_declared_feature_names() -> Vec<&'static str> {
    crate::targets::atr_tp_atr_stop::features::pairwise_declared_feature_names()
}

#[cfg(test)]
pub(crate) fn allowed_partners_for(feature: &str) -> Vec<&'static str> {
    crate::targets::atr_tp_atr_stop::features::allowed_partners_for(feature)
}

pub(crate) fn pair_allowed(left: &str, right: &str) -> bool {
    crate::targets::atr_tp_atr_stop::features::pair_allowed(left, right)
}
