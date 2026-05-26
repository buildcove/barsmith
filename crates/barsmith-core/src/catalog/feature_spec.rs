use std::collections::HashSet;

#[derive(Debug, Clone, Copy)]
pub struct PairwiseRule {
    pub feature: &'static str,
    pub use_default: bool,
    pub include: &'static [&'static str],
    pub exclude: &'static [&'static str],
}

#[derive(Debug, Clone, Copy)]
pub struct TargetFeatureSpec {
    pub boolean_note: &'static str,
    pub continuous_note: &'static str,
    pub boolean_features: &'static [&'static str],
    pub continuous_features: &'static [&'static str],
    pub pairwise_base_numeric_features: &'static [&'static str],
    pub pairwise_extra_numeric_features: &'static [&'static str],
    pub pairwise_numeric_rules: &'static [PairwiseRule],
}

impl TargetFeatureSpec {
    pub const fn new(
        boolean_note: &'static str,
        continuous_note: &'static str,
        boolean_features: &'static [&'static str],
        continuous_features: &'static [&'static str],
        pairwise_base_numeric_features: &'static [&'static str],
        pairwise_extra_numeric_features: &'static [&'static str],
        pairwise_numeric_rules: &'static [PairwiseRule],
    ) -> Self {
        Self {
            boolean_note,
            continuous_note,
            boolean_features,
            continuous_features,
            pairwise_base_numeric_features,
            pairwise_extra_numeric_features,
            pairwise_numeric_rules,
        }
    }

    pub fn pairwise_declared_feature_names(self) -> Vec<&'static str> {
        let mut names: Vec<&'static str> = Vec::new();
        names.extend_from_slice(self.pairwise_base_numeric_features);
        names.extend_from_slice(self.pairwise_extra_numeric_features);

        for rule in self.pairwise_numeric_rules {
            names.push(rule.feature);
            names.extend_from_slice(rule.include);
        }

        names.sort_unstable();
        names.dedup();
        names
    }

    pub fn searchable_numeric_feature_names(self) -> Vec<&'static str> {
        let mut names = self.pairwise_declared_feature_names();
        names.extend_from_slice(self.continuous_features);
        names.sort_unstable();
        names.dedup();
        names
    }

    pub fn allowed_partners_for(self, feature: &str) -> Vec<&'static str> {
        let rule = self.find_pairwise_rule(feature);
        let mut partners: Vec<&'static str> = Vec::new();

        if rule.map(|r| r.use_default).unwrap_or(true) {
            partners.extend_from_slice(self.pairwise_base_numeric_features);
        }
        if let Some(rule) = rule {
            partners.extend_from_slice(rule.include);
        }

        let mut excluded: HashSet<&str> = HashSet::new();
        if let Some(rule) = rule {
            for &raw in rule.exclude {
                excluded.insert(if raw == "self" { feature } else { raw });
            }
        } else {
            excluded.insert(feature);
        }

        partners
            .into_iter()
            .filter(|partner| !excluded.contains(partner))
            .collect()
    }

    pub fn pair_allowed(self, left: &str, right: &str) -> bool {
        if left == right {
            return false;
        }

        let left_partners = self.allowed_partners_for(left);
        if left_partners.contains(&right) {
            return true;
        }

        let right_partners = self.allowed_partners_for(right);
        right_partners.contains(&left)
    }

    fn find_pairwise_rule(self, name: &str) -> Option<&'static PairwiseRule> {
        self.pairwise_numeric_rules
            .iter()
            .find(|rule| rule.feature == name)
    }
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct TargetOutputSpec {
    pub id: String,
    pub default_stop_distance_column: Option<String>,
}

impl TargetOutputSpec {
    pub fn new(id: impl Into<String>, default_stop_distance_column: Option<&str>) -> Self {
        Self {
            id: id.into(),
            default_stop_distance_column: default_stop_distance_column.map(str::to_string),
        }
    }
}

#[derive(Debug, Clone, Default, Eq, PartialEq)]
pub struct TargetOutputCatalog {
    targets: Vec<TargetOutputSpec>,
}

impl TargetOutputCatalog {
    pub fn empty() -> Self {
        Self {
            targets: Vec::new(),
        }
    }

    pub fn new(targets: Vec<TargetOutputSpec>) -> Self {
        Self { targets }
    }

    pub fn is_target_output_column(&self, name: &str) -> bool {
        if name == "rr_long" || name == "rr_short" || name.starts_with("rr_") {
            return true;
        }

        self.targets.iter().any(|target| {
            name == target.id
                || name
                    .strip_prefix(target.id.as_str())
                    .is_some_and(|suffix| TARGET_SUFFIXES.contains(&suffix))
                || target
                    .default_stop_distance_column
                    .as_ref()
                    .is_some_and(|column| column == name)
        })
    }
}

const TARGET_SUFFIXES: &[&str] = &[
    "_long",
    "_short",
    "_eligible",
    "_eligible_long",
    "_eligible_short",
    "_exit_i",
    "_exit_i_long",
    "_exit_i_short",
    "_risk",
    "_risk_long",
    "_risk_short",
];
