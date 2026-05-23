use std::process::Command;

#[test]
fn official_cli_prints_version() {
    let output = Command::new(env!("CARGO_BIN_EXE_barsmith"))
        .arg("--version")
        .output()
        .expect("run official barsmith CLI");

    assert!(
        output.status.success(),
        "official CLI exited with {:?}: {}",
        output.status.code(),
        String::from_utf8_lossy(&output.stderr)
    );

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.starts_with("barsmith 0.1.0"), "{stdout}");
}
