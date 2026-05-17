pub fn hammer(open: &[f64], high: &[f64], low: &[f64], close: &[f64]) -> Vec<bool> {
    candle_parts(open, high, low, close)
        .into_iter()
        .map(|parts| {
            parts.body > 0.0
                && parts.lower_wick >= parts.body * 2.0
                && parts.upper_wick <= parts.body
        })
        .collect()
}

pub fn shooting_star(open: &[f64], high: &[f64], low: &[f64], close: &[f64]) -> Vec<bool> {
    candle_parts(open, high, low, close)
        .into_iter()
        .map(|parts| {
            parts.body > 0.0
                && parts.upper_wick >= parts.body * 2.0
                && parts.lower_wick <= parts.body
        })
        .collect()
}

pub fn bullish_engulfing(open: &[f64], close: &[f64]) -> Vec<bool> {
    engulfing(open, close, true)
}

pub fn bearish_engulfing(open: &[f64], close: &[f64]) -> Vec<bool> {
    engulfing(open, close, false)
}

struct CandleParts {
    body: f64,
    upper_wick: f64,
    lower_wick: f64,
}

fn candle_parts(open: &[f64], high: &[f64], low: &[f64], close: &[f64]) -> Vec<CandleParts> {
    let len = open.len().min(high.len()).min(low.len()).min(close.len());
    let mut out = Vec::with_capacity(len);
    for idx in 0..len {
        let body = (close[idx] - open[idx]).abs();
        let upper_wick = high[idx] - open[idx].max(close[idx]);
        let lower_wick = open[idx].min(close[idx]) - low[idx];
        out.push(CandleParts {
            body,
            upper_wick,
            lower_wick,
        });
    }
    out
}

fn engulfing(open: &[f64], close: &[f64], bullish: bool) -> Vec<bool> {
    let len = open.len().min(close.len());
    let mut out = vec![false; len];
    for idx in 1..len {
        let current_green = close[idx] > open[idx];
        let previous_red = close[idx - 1] < open[idx - 1];
        let current_red = close[idx] < open[idx];
        let previous_green = close[idx - 1] > open[idx - 1];
        let current_body = (close[idx] - open[idx]).abs();
        let previous_body = (close[idx - 1] - open[idx - 1]).abs();
        out[idx] = if bullish {
            current_green && previous_red && current_body > previous_body
        } else {
            current_red && previous_green && current_body > previous_body
        };
    }
    out
}
