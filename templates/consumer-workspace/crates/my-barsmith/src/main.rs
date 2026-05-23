fn main() -> anyhow::Result<()> {
    barsmith_bars::run_with_registry(my_barsmith_targets::TARGET_REGISTRY)
}
