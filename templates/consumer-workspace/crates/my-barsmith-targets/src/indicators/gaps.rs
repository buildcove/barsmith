pub fn gap_from_previous_close_pct(open: &[f64], close: &[f64]) -> Vec<f64> {
    let len = open.len().min(close.len());
    let mut out = vec![0.0; len];
    for idx in 1..len {
        let previous_close = close[idx - 1];
        out[idx] = if open[idx].is_finite()
            && previous_close.is_finite()
            && previous_close.abs() >= f64::EPSILON
        {
            (open[idx] - previous_close) / previous_close
        } else {
            0.0
        };
    }
    out
}

