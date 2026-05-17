use super::moving_average::rma;

pub fn atr(high: &[f64], low: &[f64], close: &[f64], period: usize) -> Vec<f64> {
    let len = high.len().min(low.len()).min(close.len());
    let mut true_range = vec![f64::NAN; len];
    for idx in 0..len {
        let high_low = high[idx] - low[idx];
        let high_close = if idx == 0 {
            high_low
        } else {
            (high[idx] - close[idx - 1]).abs()
        };
        let low_close = if idx == 0 {
            high_low
        } else {
            (low[idx] - close[idx - 1]).abs()
        };
        true_range[idx] = high_low.max(high_close).max(low_close);
    }
    rma(&true_range, period)
}
