use std::process::Command;

#[test]
fn version_reports_development_status() {
    let output = Command::new(env!("CARGO_BIN_EXE_awg-proxy"))
        .arg("--version")
        .output()
        .expect("run binary");
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stdout).contains("development scaffold"));
}

#[test]
fn default_invocation_fails_closed() {
    let output = Command::new(env!("CARGO_BIN_EXE_awg-proxy"))
        .output()
        .expect("run binary");
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("not implemented"));
}
