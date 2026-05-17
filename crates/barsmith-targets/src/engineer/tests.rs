use barsmith_core::Direction;

use crate::targets::common::barrier::{
    TickRoundMode, compute_atr_tp_atr_stop_target_resolution, quantize_price_to_tick,
};

#[test]
fn atr_stop_long_uses_tick_rounded_stop_distance() {
    let open = vec![100.0, 101.0, 101.0];
    let high = vec![101.0, 102.25, 102.5];
    let low = vec![99.0, 100.5, 100.75];
    let close = vec![101.0, 101.5, 102.0];
    let atr = vec![0.6, 0.6, 0.6];

    let target = compute_atr_tp_atr_stop_target_resolution(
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

    let target = compute_atr_tp_atr_stop_target_resolution(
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
