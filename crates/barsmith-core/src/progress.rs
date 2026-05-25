use crate::config::Config;

#[derive(Debug)]
pub struct ProgressTracker {
    processed: usize,
    limit: Option<usize>,
    start_offset: usize,
}

impl ProgressTracker {
    pub fn new(config: &Config) -> Self {
        let start_offset = config.resume_offset as usize;
        Self {
            processed: start_offset,
            limit: config.max_combos,
            start_offset,
        }
    }

    pub fn processed(&self) -> usize {
        self.processed
    }

    pub fn start_offset(&self) -> usize {
        self.start_offset
    }

    pub fn processed_since_start(&self) -> usize {
        self.processed.saturating_sub(self.start_offset)
    }

    pub fn next_batch_size(&self, requested: usize) -> usize {
        match self.limit {
            Some(limit) => requested.min(limit.saturating_sub(self.processed)),
            None => requested,
        }
    }

    pub fn record_batch(&mut self, batch_size: usize) -> bool {
        self.processed += batch_size;
        self.limit.is_none_or(|limit| self.processed < limit)
    }
}

#[derive(Debug, Clone)]
pub struct PlannedProgressCursor {
    planned: usize,
    limit: Option<usize>,
}

impl PlannedProgressCursor {
    #[cfg(test)]
    pub(crate) fn for_test(planned: usize, limit: Option<usize>) -> Self {
        Self { planned, limit }
    }

    pub fn from_committed(tracker: &ProgressTracker) -> Self {
        Self {
            planned: tracker.processed(),
            limit: tracker.limit,
        }
    }

    pub fn planned(&self) -> usize {
        self.planned
    }

    pub fn next_batch_size(&self, requested: usize) -> usize {
        match self.limit {
            Some(limit) => requested.min(limit.saturating_sub(self.planned)),
            None => requested,
        }
    }

    pub fn record_planned_batch(&mut self, batch_size: usize) -> bool {
        self.planned += batch_size;
        self.limit.is_none_or(|limit| self.planned < limit)
    }
}

#[cfg(test)]
mod tests {
    use super::{PlannedProgressCursor, ProgressTracker};

    fn tracker(processed: usize, limit: Option<usize>) -> ProgressTracker {
        ProgressTracker {
            processed,
            limit,
            start_offset: processed,
        }
    }

    #[test]
    fn next_batch_size_caps_to_remaining_limit() {
        let tracker = tracker(8, Some(10));

        assert_eq!(tracker.next_batch_size(16), 2);
    }

    #[test]
    fn next_batch_size_returns_zero_after_limit() {
        let tracker = tracker(10, Some(10));

        assert_eq!(tracker.next_batch_size(16), 0);
    }

    #[test]
    fn next_batch_size_preserves_requested_size_without_limit() {
        let tracker = tracker(8, None);

        assert_eq!(tracker.next_batch_size(16), 16);
    }

    #[test]
    fn planned_cursor_can_run_ahead_of_committed_progress() {
        let tracker = tracker(10, Some(25));
        let mut planner = PlannedProgressCursor::from_committed(&tracker);

        assert_eq!(planner.planned(), 10);
        assert_eq!(planner.next_batch_size(8), 8);
        assert!(planner.record_planned_batch(8));

        assert_eq!(
            tracker.processed(),
            10,
            "planning lookahead must not advance committed progress"
        );
        assert_eq!(planner.planned(), 18);
        assert_eq!(planner.next_batch_size(8), 7);
        assert!(!planner.record_planned_batch(7));
        assert_eq!(planner.next_batch_size(8), 0);
    }
}
