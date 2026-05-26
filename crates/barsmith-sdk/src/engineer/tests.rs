use barsmith_core::Direction;

use crate::targets::common::barrier::{
    TickRoundMode, compute_atr_bracket_target_resolution,
    compute_atr_multiple_bracket_target_resolution, quantize_price_to_tick,
};

#[test]
fn atr_stop_long_uses_tick_rounded_stop_distance() {
    let open = vec![100.0, 101.0, 101.0];
    let high = vec![101.0, 102.25, 102.5];
    let low = vec![99.0, 100.5, 100.75];
    let close = vec![101.0, 101.5, 102.0];
    let atr = vec![0.6, 0.6, 0.6];

    let target = compute_atr_bracket_target_resolution(
        &open,
        &high,
        &low,
        &close,
        &atr,
        Some(0.25),
        None,
        Direction::Long,
    );

    assert!(target.long[0]);
    assert!((target.rr_long[0] - 1.0).abs() < f64::EPSILON);
    assert_eq!(target.exit_i_long[0], Some(1));
    assert_eq!(target.risk_long_values()[0], 0.75);
}

#[test]
fn atr_stop_short_uses_tick_rounded_stop_distance() {
    let open = vec![100.0, 99.0, 99.0];
    let high = vec![101.0, 99.5, 99.25];
    let low = vec![99.0, 98.0, 97.75];
    let close = vec![99.0, 98.5, 98.0];
    let atr = vec![0.6, 0.6, 0.6];

    let target = compute_atr_bracket_target_resolution(
        &open,
        &high,
        &low,
        &close,
        &atr,
        Some(0.25),
        None,
        Direction::Short,
    );

    assert!(target.short[0]);
    assert!((target.rr_short[0] - 1.0).abs() < f64::EPSILON);
    assert_eq!(target.exit_i_short[0], Some(1));
    assert_eq!(target.risk_short_values()[0], 0.75);
}

#[test]
fn price_quantization_matches_contract_tick_grid() {
    assert_eq!(
        quantize_price_to_tick(100.12, 0.25, TickRoundMode::Floor),
        100.0
    );
}

#[test]
fn two_x_atr_stop_gap_open_prices_exit_at_the_open() {
    let target = compute_atr_multiple_bracket_target_resolution(
        &[100.0, 98.0],
        &[101.5, 99.0],
        &[99.5, 97.5],
        &[101.0, 98.5],
        &[2.0, 2.0],
        2.0,
        1.0,
        None,
        None,
        Direction::Long,
    );

    assert!(!target.long[0]);
    assert!((target.rr_long[0] + 1.5).abs() < f64::EPSILON);
    assert_eq!(target.exit_i_long[0], Some(1));
    assert_eq!(target.risk_long_values()[0], 2.0);
}

#[test]
fn two_x_atr_stop_is_not_resolved_on_the_signal_bar() {
    let target = compute_atr_multiple_bracket_target_resolution(
        &[100.0, 101.1],
        &[106.0, 101.3],
        &[98.0, 100.9],
        &[101.0, 101.1],
        &[2.0, 2.0],
        2.0,
        1.0,
        None,
        None,
        Direction::Long,
    );

    assert!(!target.long[0]);
    assert!(target.rr_long[0].is_nan());
    assert_eq!(target.exit_i_long[0], None);
}

#[test]
fn two_x_atr_stop_treats_same_future_bar_stop_as_conservative_winner() {
    let target = compute_atr_multiple_bracket_target_resolution(
        &[100.0, 101.0],
        &[101.5, 106.0],
        &[99.5, 98.0],
        &[101.0, 101.5],
        &[2.0, 2.0],
        2.0,
        1.0,
        None,
        None,
        Direction::Long,
    );

    assert!(!target.long[0]);
    assert!((target.rr_long[0] + 1.0).abs() < f64::EPSILON);
    assert_eq!(target.exit_i_long[0], Some(1));
}

#[test]
fn two_x_atr_stop_exits_at_cutoff_close_when_no_barrier_is_hit() {
    let target = compute_atr_multiple_bracket_target_resolution(
        &[100.0, 101.1, 101.4],
        &[101.2, 101.5, 101.8],
        &[99.8, 100.9, 101.0],
        &[101.0, 101.2, 101.5],
        &[2.0, 2.0, 2.0],
        2.0,
        1.0,
        None,
        Some(2),
        Direction::Long,
    );

    assert!(!target.long[0]);
    assert!((target.rr_long[0] - 0.25).abs() < f64::EPSILON);
    assert_eq!(target.exit_i_long[0], Some(2));
}

#[test]
fn two_x_atr_stop_respects_requested_direction() {
    let bullish_signal = compute_atr_multiple_bracket_target_resolution(
        &[100.0, 101.0],
        &[101.5, 106.0],
        &[99.5, 100.5],
        &[101.0, 105.0],
        &[2.0, 2.0],
        2.0,
        1.0,
        None,
        None,
        Direction::Short,
    );
    assert!(!bullish_signal.long[0]);
    assert!(bullish_signal.rr_long[0].is_nan());

    let bearish_signal = compute_atr_multiple_bracket_target_resolution(
        &[101.0, 100.0],
        &[101.5, 100.5],
        &[99.5, 96.0],
        &[100.0, 97.0],
        &[2.0, 2.0],
        2.0,
        1.0,
        None,
        None,
        Direction::Long,
    );
    assert!(!bearish_signal.short[0]);
    assert!(bearish_signal.rr_short[0].is_nan());
}
