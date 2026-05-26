#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MonthSplit {
    Train,
    Validation,
    Holdout,
}

impl MonthSplit {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Train => "train",
            Self::Validation => "validation",
            Self::Holdout => "holdout",
        }
    }
}

pub fn classify_month_split(
    month: &str,
    train_end: &str,
    validation_start: &str,
    validation_end: &str,
) -> MonthSplit {
    if month <= train_end {
        MonthSplit::Train
    } else if month >= validation_start && month <= validation_end {
        MonthSplit::Validation
    } else {
        MonthSplit::Holdout
    }
}

pub fn month_matches_split(
    month: &str,
    train_end: &str,
    validation_start: &str,
    validation_end: &str,
    holdout_start: &str,
    split: MonthSplit,
) -> bool {
    match split {
        MonthSplit::Train => month <= train_end,
        MonthSplit::Validation => month >= validation_start && month <= validation_end,
        MonthSplit::Holdout => month >= holdout_start,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn month_classification_uses_entry_cohort_boundaries() {
        assert_eq!(
            classify_month_split("2014-12", "2014-12", "2015-01", "2019-12"),
            MonthSplit::Train
        );
        assert_eq!(
            classify_month_split("2015-01", "2014-12", "2015-01", "2019-12"),
            MonthSplit::Validation
        );
        assert_eq!(
            classify_month_split("2019-12", "2014-12", "2015-01", "2019-12"),
            MonthSplit::Validation
        );
        assert_eq!(
            classify_month_split("2020-01", "2014-12", "2015-01", "2019-12"),
            MonthSplit::Holdout
        );
    }

    #[test]
    fn split_match_can_require_explicit_holdout_start() {
        assert!(month_matches_split(
            "2020-01",
            "2014-12",
            "2015-01",
            "2019-12",
            "2020-01",
            MonthSplit::Holdout
        ));
        assert!(!month_matches_split(
            "2019-12",
            "2014-12",
            "2015-01",
            "2019-12",
            "2020-01",
            MonthSplit::Holdout
        ));
    }
}
