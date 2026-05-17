pub(crate) enum TickRoundMode {
    Floor,
    Ceil,
}

pub(crate) fn quantize_price_to_tick(price: f64, tick_size: f64, mode: TickRoundMode) -> f64 {
    if !price.is_finite() || tick_size <= 0.0 {
        return price;
    }
    let ticks = price / tick_size;
    let rounded = match mode {
        TickRoundMode::Floor => ticks.floor(),
        TickRoundMode::Ceil => ticks.ceil(),
    };
    rounded * tick_size
}
