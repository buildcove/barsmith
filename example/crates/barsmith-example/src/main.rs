fn main() -> anyhow::Result<()> {
    barsmith_bars::run_with_registry(barsmith_example_targets::EXAMPLE_TARGET_REGISTRY)
}
