pub fn ema(values: &[f64], period: usize) -> Vec<f64> {
    let mut out = vec![f64::NAN; values.len()];
    if period == 0 || values.len() < period {
        return out;
    }

    let alpha = 2.0 / (period as f64 + 1.0);
    let seed = values[..period].iter().sum::<f64>() / period as f64;
    out[period - 1] = seed;

    let mut previous = seed;
    for idx in period..values.len() {
        previous = alpha * values[idx] + (1.0 - alpha) * previous;
        out[idx] = previous;
    }
    out
}

pub fn sma(values: &[f64], period: usize) -> Vec<f64> {
    let mut out = vec![f64::NAN; values.len()];
    if period == 0 || values.len() < period {
        return out;
    }

    let mut sum = 0.0;
    let mut finite_count = 0usize;
    for idx in 0..values.len() {
        let value = values[idx];
        if value.is_finite() {
            sum += value;
            finite_count += 1;
        }
        if idx >= period {
            let old = values[idx - period];
            if old.is_finite() {
                sum -= old;
                finite_count -= 1;
            }
        }
        if idx + 1 >= period && finite_count == period {
            out[idx] = sum / period as f64;
        }
    }
    out
}

pub fn rma(values: &[f64], period: usize) -> Vec<f64> {
    let mut out = vec![f64::NAN; values.len()];
    if period == 0 {
        return out;
    }

    let alpha = 1.0 / period as f64;
    let mut previous = None;
    for (idx, value) in values.iter().copied().enumerate() {
        if !value.is_finite() {
            if let Some(prev) = previous {
                out[idx] = prev;
            }
            continue;
        }
        let next = match previous {
            Some(prev) => alpha * value + (1.0 - alpha) * prev,
            None => value,
        };
        out[idx] = next;
        previous = Some(next);
    }
    out
}
