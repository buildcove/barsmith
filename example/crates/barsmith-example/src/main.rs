fn main() -> anyhow::Result<()> {
    barsmith::run_with_registry(barsmith_example_targets::EXAMPLE_TARGET_REGISTRY)
}
