fn main() -> anyhow::Result<()> {
    barsmith::run_with_registry(my_barsmith_targets::TARGET_REGISTRY)
}

