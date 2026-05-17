use super::moving_average::rma;

pub fn rsi(close: &[f64], period: usize) -> Vec<f64> {
    let mut gains = vec![f64::NAN; close.len()];
    let mut losses = vec![f64::NAN; close.len()];
    for idx in 1..close.len() {
        let change = close[idx] - close[idx - 1];
        gains[idx] = change.max(0.0);
        losses[idx] = (-change).max(0.0);
    }

    let avg_gain = rma(&gains, period);
    let avg_loss = rma(&losses, period);
    avg_gain
        .iter()
        .zip(avg_loss.iter())
        .map(|(gain, loss)| {
            if !gain.is_finite() || !loss.is_finite() {
                f64::NAN
            } else if loss.abs() < f64::EPSILON {
                100.0
            } else {
                100.0 - (100.0 / (1.0 + gain / loss))
            }
        })
        .collect()
}
