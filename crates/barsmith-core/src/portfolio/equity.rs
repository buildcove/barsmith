use chrono::{Datelike, NaiveDate};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EquityPoint {
    pub date: NaiveDate,
    pub equity: f64,
    pub cash: f64,
    pub active_slots: usize,
    pub stale_mark_slots: usize,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct EquityMetrics {
    pub cagr: f64,
    pub total_return: f64,
    pub max_drawdown: f64,
    pub calmar: f64,
    pub equity_curve_r2: f64,
    pub equity_curve_r2_months: usize,
    pub equity_curve_r2_slope: f64,
    pub annualized_volatility: f64,
    pub sharpe: f64,
    pub sortino: f64,
}

pub fn calculate_equity_metrics(rows: &[EquityPoint]) -> EquityMetrics {
    calculate_equity_metrics_with_r2_lookback(rows, None)
}

pub fn calculate_equity_metrics_with_r2_lookback(
    rows: &[EquityPoint],
    r2_lookback_months: Option<usize>,
) -> EquityMetrics {
    if rows.len() < 2 {
        return EquityMetrics::default();
    }
    let (Some(first_row), Some(last_row)) = (rows.first(), rows.last()) else {
        return EquityMetrics::default();
    };
    let first = first_row.equity;
    let last = last_row.equity;
    if first <= 0.0 || last <= 0.0 {
        return EquityMetrics::default();
    }

    let days = (last_row.date - first_row.date).num_days().max(1) as f64;
    let total_return = last / first - 1.0;
    let cagr = (last / first).powf(365.25 / days) - 1.0;
    let max_drawdown = max_drawdown(rows);
    let return_stats = daily_return_stats(rows);
    let annualized_volatility = return_stats.stddev * 252.0_f64.sqrt();
    let mean_daily = return_stats.mean;
    let sharpe = if annualized_volatility > 0.0 {
        mean_daily * 252.0 / annualized_volatility
    } else {
        0.0
    };
    let downside_vol = return_stats.downside_stddev * 252.0_f64.sqrt();
    let sortino = if downside_vol > 0.0 {
        mean_daily * 252.0 / downside_vol
    } else {
        0.0
    };
    let calmar = if max_drawdown < 0.0 {
        cagr / max_drawdown.abs()
    } else {
        0.0
    };
    let trend = equity_curve_trend(rows, r2_lookback_months);

    EquityMetrics {
        cagr,
        total_return,
        max_drawdown,
        calmar,
        equity_curve_r2: trend.r2,
        equity_curve_r2_months: trend.months,
        equity_curve_r2_slope: trend.slope,
        annualized_volatility,
        sharpe,
        sortino,
    }
}

pub fn estimated_equity_month_count(rows: &[EquityPoint]) -> usize {
    let (Some(first), Some(last)) = (rows.first(), rows.last()) else {
        return 0;
    };
    let year_delta = last.date.year() - first.date.year();
    let month_delta = last.date.month() as i32 - first.date.month() as i32;
    (year_delta * 12 + month_delta + 1).max(0) as usize
}

#[derive(Debug, Clone, Copy, Default)]
struct DailyReturnStats {
    mean: f64,
    stddev: f64,
    downside_stddev: f64,
}

fn daily_return_stats(rows: &[EquityPoint]) -> DailyReturnStats {
    let mut count = 0usize;
    let mut sum = 0.0;
    let mut downside_count = 0usize;
    let mut downside_sum = 0.0;

    for daily_return in daily_returns(rows) {
        count += 1;
        sum += daily_return;
        if daily_return < 0.0 {
            downside_count += 1;
            downside_sum += daily_return;
        }
    }

    let mean = if count > 0 { sum / count as f64 } else { 0.0 };
    let downside_mean = if downside_count > 0 {
        downside_sum / downside_count as f64
    } else {
        0.0
    };

    let mut variance_sum = 0.0;
    let mut downside_variance_sum = 0.0;
    for daily_return in daily_returns(rows) {
        let diff = daily_return - mean;
        variance_sum += diff * diff;
        if daily_return < 0.0 {
            let downside_diff = daily_return - downside_mean;
            downside_variance_sum += downside_diff * downside_diff;
        }
    }

    DailyReturnStats {
        mean,
        stddev: sample_stddev(count, variance_sum),
        downside_stddev: sample_stddev(downside_count, downside_variance_sum),
    }
}

fn daily_returns(rows: &[EquityPoint]) -> impl Iterator<Item = f64> + '_ {
    rows.windows(2).filter_map(|pair| {
        let prev = pair[0].equity;
        let next = pair[1].equity;
        (prev > 0.0).then_some(next / prev - 1.0)
    })
}

fn sample_stddev(count: usize, variance_sum: f64) -> f64 {
    if count < 2 {
        return 0.0;
    }
    (variance_sum / (count - 1) as f64).sqrt()
}

#[derive(Debug, Clone, Copy, Default)]
struct EquityTrend {
    r2: f64,
    months: usize,
    slope: f64,
}

fn equity_curve_trend(rows: &[EquityPoint], r2_lookback_months: Option<usize>) -> EquityTrend {
    let monthly = month_end_log_equity(rows);
    if monthly.len() < 2 {
        return EquityTrend::default();
    }
    let monthly = r2_lookback_months
        .filter(|months| *months > 0 && monthly.len() > *months)
        .map(|months| &monthly[monthly.len() - months..])
        .unwrap_or(monthly.as_slice());
    let n = monthly.len() as f64;
    let mean_x = (n - 1.0) / 2.0;
    let mean_y = monthly.iter().sum::<f64>() / n;

    let mut sxx = 0.0;
    let mut sxy = 0.0;
    let mut sst = 0.0;
    for (idx, y) in monthly.iter().copied().enumerate() {
        let x = idx as f64;
        let dx = x - mean_x;
        let dy = y - mean_y;
        sxx += dx * dx;
        sxy += dx * dy;
        sst += dy * dy;
    }
    if sxx <= f64::EPSILON || sst <= f64::EPSILON {
        return EquityTrend {
            r2: 0.0,
            months: monthly.len(),
            slope: 0.0,
        };
    }

    let slope = sxy / sxx;
    let intercept = mean_y - slope * mean_x;
    let mut sse = 0.0;
    for (idx, y) in monthly.iter().copied().enumerate() {
        let predicted = intercept + slope * idx as f64;
        let residual = y - predicted;
        sse += residual * residual;
    }
    let r2 = (1.0 - sse / sst).clamp(0.0, 1.0);
    EquityTrend {
        r2,
        months: monthly.len(),
        slope,
    }
}

fn month_end_log_equity(rows: &[EquityPoint]) -> Vec<f64> {
    let mut monthly = Vec::with_capacity(estimated_equity_month_count(rows));
    let mut current_month = None;
    let mut last_equity = None;
    for row in rows {
        let month = (row.date.year(), row.date.month());
        if current_month.is_some_and(|current| current != month) {
            if let Some(equity) = last_equity {
                monthly.push(equity);
            }
        }
        current_month = Some(month);
        last_equity = (row.equity > 0.0 && row.equity.is_finite()).then_some(row.equity.ln());
    }
    if let Some(equity) = last_equity {
        monthly.push(equity);
    }
    monthly
}

fn max_drawdown(rows: &[EquityPoint]) -> f64 {
    let mut peak = f64::NEG_INFINITY;
    let mut worst = 0.0;
    for row in rows {
        peak = peak.max(row.equity);
        if peak > 0.0 {
            worst = f64::min(worst, row.equity / peak - 1.0);
        }
    }
    worst
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metrics_return_stats_match_vector_semantics() {
        let rows = [
            equity_point(date(2020, 1, 1), 1.0),
            equity_point(date(2020, 1, 2), 1.1),
            equity_point(date(2020, 1, 3), 0.99),
            equity_point(date(2020, 1, 6), 0.792),
            equity_point(date(2020, 1, 7), 0.9504),
        ];

        let returns = rows
            .windows(2)
            .filter_map(|pair| {
                let prev = pair[0].equity;
                let next = pair[1].equity;
                (prev > 0.0).then_some(next / prev - 1.0)
            })
            .collect::<Vec<_>>();
        let downside = returns
            .iter()
            .copied()
            .filter(|value| *value < 0.0)
            .collect::<Vec<_>>();

        let metrics = calculate_equity_metrics(&rows);
        let annualized_volatility = vector_stddev(&returns) * 252.0_f64.sqrt();
        let downside_volatility = vector_stddev(&downside) * 252.0_f64.sqrt();
        let mean_daily = vector_mean(&returns);

        assert_close(metrics.max_drawdown, 0.792 / 1.1 - 1.0);
        assert_close(metrics.annualized_volatility, annualized_volatility);
        assert_close(metrics.sharpe, mean_daily * 252.0 / annualized_volatility);
        assert_close(metrics.sortino, mean_daily * 252.0 / downside_volatility);
    }

    #[test]
    fn estimated_month_count_spans_inclusive_calendar_months() {
        let rows = [
            equity_point(date(2020, 12, 31), 1.0),
            equity_point(date(2021, 2, 1), 1.1),
        ];

        assert_eq!(estimated_equity_month_count(&rows), 3);
        assert_eq!(estimated_equity_month_count(&[]), 0);
    }

    fn date(year: i32, month: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(year, month, day).expect("test date should be valid")
    }

    fn equity_point(date: NaiveDate, equity: f64) -> EquityPoint {
        EquityPoint {
            date,
            equity,
            cash: equity,
            active_slots: 0,
            stale_mark_slots: 0,
        }
    }

    fn vector_mean(values: &[f64]) -> f64 {
        if values.is_empty() {
            return 0.0;
        }
        values.iter().sum::<f64>() / values.len() as f64
    }

    fn vector_stddev(values: &[f64]) -> f64 {
        if values.len() < 2 {
            return 0.0;
        }
        let avg = vector_mean(values);
        let variance = values
            .iter()
            .map(|value| {
                let diff = value - avg;
                diff * diff
            })
            .sum::<f64>()
            / (values.len() - 1) as f64;
        variance.sqrt()
    }

    fn assert_close(actual: f64, expected: f64) {
        assert!(
            (actual - expected).abs() <= 1e-12,
            "actual={actual} expected={expected}"
        );
    }
}
