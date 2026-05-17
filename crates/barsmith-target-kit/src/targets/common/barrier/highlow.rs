use barsmith_core::Direction;

use super::{
    SMALL_DIVISOR,
    resolution::TargetResolution,
    tick::{TickRoundMode, quantize_price_to_tick},
};

pub fn compute_atr_bracket_target_resolution(
    open: &[f64],
    high: &[f64],
    low: &[f64],
    close: &[f64],
    atr: &[f64],
    tick_size: Option<f64>,
    resolve_end_idx: Option<usize>,
    direction: Direction,
) -> TargetResolution {
    compute_atr_multiple_bracket_target_resolution(
        open,
        high,
        low,
        close,
        atr,
        1.0,
        1.0,
        tick_size,
        resolve_end_idx,
        direction,
    )
}

pub fn compute_atr_multiple_bracket_target_resolution(
    open: &[f64],
    high: &[f64],
    low: &[f64],
    close: &[f64],
    atr: &[f64],
    take_profit_atr_multiple: f64,
    stop_atr_multiple: f64,
    tick_size: Option<f64>,
    resolve_end_idx: Option<usize>,
    direction: Direction,
) -> TargetResolution {
    let len = open
        .len()
        .min(high.len())
        .min(low.len())
        .min(close.len())
        .min(atr.len());
    let mut out = TargetResolution::new(len, true);
    if len < 2
        || !take_profit_atr_multiple.is_finite()
        || !stop_atr_multiple.is_finite()
        || take_profit_atr_multiple <= 0.0
        || stop_atr_multiple <= 0.0
    {
        return out;
    }

    let cutoff_horizon = resolve_end_idx.unwrap_or(len - 1).min(len - 1);
    let want_long = matches!(direction, Direction::Long | Direction::Both);
    let want_short = matches!(direction, Direction::Short | Direction::Both);

    for idx in 0..(len - 1) {
        let cap_to_cutoff = resolve_end_idx.is_some() && idx <= cutoff_horizon;
        let local_horizon = if cap_to_cutoff {
            cutoff_horizon
        } else {
            len - 1
        };
        if idx >= local_horizon {
            continue;
        }

        let open_idx = open[idx];
        let close_idx = close[idx];
        let high_idx = high[idx];
        let low_idx = low[idx];
        let atr_idx = atr[idx];
        if !open_idx.is_finite()
            || !close_idx.is_finite()
            || !high_idx.is_finite()
            || !low_idx.is_finite()
            || !atr_idx.is_finite()
        {
            continue;
        }

        let body = close_idx - open_idx;
        if body.abs() <= f64::EPSILON {
            continue;
        }

        let entry = close_idx;
        if body > 0.0 {
            if !want_long {
                continue;
            }
            resolve_long(
                idx,
                local_horizon,
                cap_to_cutoff,
                entry,
                atr_idx,
                open,
                high,
                low,
                close,
                take_profit_atr_multiple,
                stop_atr_multiple,
                tick_size,
                &mut out,
            );
        } else {
            if !want_short {
                continue;
            }
            resolve_short(
                idx,
                local_horizon,
                cap_to_cutoff,
                entry,
                atr_idx,
                open,
                high,
                low,
                close,
                take_profit_atr_multiple,
                stop_atr_multiple,
                tick_size,
                &mut out,
            );
        }
    }

    out
}

fn resolve_long(
    idx: usize,
    local_horizon: usize,
    cap_to_cutoff: bool,
    entry: f64,
    atr: f64,
    open: &[f64],
    high: &[f64],
    low: &[f64],
    close: &[f64],
    take_profit_atr_multiple: f64,
    stop_atr_multiple: f64,
    tick_size: Option<f64>,
    out: &mut TargetResolution,
) {
    let stop_raw = entry - atr * stop_atr_multiple;
    let stop = if let Some(ts) = tick_size {
        quantize_price_to_tick(stop_raw, ts, TickRoundMode::Floor)
    } else {
        stop_raw
    };
    if !stop.is_finite() || stop >= entry {
        return;
    }

    let risk = entry - stop;
    if risk <= SMALL_DIVISOR {
        return;
    }

    let tp_raw = entry + atr * take_profit_atr_multiple;
    let tp = if let Some(ts) = tick_size {
        quantize_price_to_tick(tp_raw, ts, TickRoundMode::Ceil)
    } else {
        tp_raw
    };
    if !tp.is_finite() {
        return;
    }

    let mut rr = f64::NAN;
    let mut hit_tp = false;
    let mut exit_idx = None;
    for j in (idx + 1)..=local_horizon {
        let o = open[j];
        let h = high[j];
        let l = low[j];
        if !h.is_finite() || !l.is_finite() {
            continue;
        }
        if o.is_finite() {
            if o <= stop {
                rr = (o - entry) / risk;
                hit_tp = false;
                exit_idx = Some(j);
                break;
            }
            if o >= tp {
                rr = (o - entry) / risk;
                hit_tp = true;
                exit_idx = Some(j);
                break;
            }
        }
        if l <= stop {
            rr = -1.0;
            hit_tp = false;
            exit_idx = Some(j);
            break;
        }
        if h >= tp {
            rr = (tp - entry) / risk;
            hit_tp = true;
            exit_idx = Some(j);
            break;
        }
    }

    if !rr.is_finite() && cap_to_cutoff {
        let exit = close[local_horizon];
        if exit.is_finite() {
            rr = (exit - entry) / risk;
            exit_idx = Some(local_horizon);
        }
    }

    if rr.is_finite() {
        out.rr_long[idx] = rr;
        out.long[idx] = hit_tp;
        out.exit_i_long[idx] = exit_idx;
        if let Some(risk_long) = out.risk_long.as_mut() {
            risk_long[idx] = risk;
        }
    }
}

fn resolve_short(
    idx: usize,
    local_horizon: usize,
    cap_to_cutoff: bool,
    entry: f64,
    atr: f64,
    open: &[f64],
    high: &[f64],
    low: &[f64],
    close: &[f64],
    take_profit_atr_multiple: f64,
    stop_atr_multiple: f64,
    tick_size: Option<f64>,
    out: &mut TargetResolution,
) {
    let stop_raw = entry + atr * stop_atr_multiple;
    let stop = if let Some(ts) = tick_size {
        quantize_price_to_tick(stop_raw, ts, TickRoundMode::Ceil)
    } else {
        stop_raw
    };
    if !stop.is_finite() || stop <= entry {
        return;
    }

    let risk = stop - entry;
    if risk <= SMALL_DIVISOR {
        return;
    }

    let tp_raw = entry - atr * take_profit_atr_multiple;
    let tp = if let Some(ts) = tick_size {
        quantize_price_to_tick(tp_raw, ts, TickRoundMode::Floor)
    } else {
        tp_raw
    };
    if !tp.is_finite() {
        return;
    }

    let mut rr = f64::NAN;
    let mut hit_tp = false;
    let mut exit_idx = None;
    for j in (idx + 1)..=local_horizon {
        let o = open[j];
        let h = high[j];
        let l = low[j];
        if !h.is_finite() || !l.is_finite() {
            continue;
        }
        if o.is_finite() {
            if o >= stop {
                rr = (entry - o) / risk;
                hit_tp = false;
                exit_idx = Some(j);
                break;
            }
            if o <= tp {
                rr = (entry - o) / risk;
                hit_tp = true;
                exit_idx = Some(j);
                break;
            }
        }
        if h >= stop {
            rr = -1.0;
            hit_tp = false;
            exit_idx = Some(j);
            break;
        }
        if l <= tp {
            rr = (entry - tp) / risk;
            hit_tp = true;
            exit_idx = Some(j);
            break;
        }
    }

    if !rr.is_finite() && cap_to_cutoff {
        let exit = close[local_horizon];
        if exit.is_finite() {
            rr = (entry - exit) / risk;
            exit_idx = Some(local_horizon);
        }
    }

    if rr.is_finite() {
        out.rr_short[idx] = rr;
        out.short[idx] = hit_tp;
        out.exit_i_short[idx] = exit_idx;
        if let Some(risk_short) = out.risk_short.as_mut() {
            risk_short[idx] = risk;
        }
    }
}
