use std::process::{Command, Output};

fn binary() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_awg-proxy"));
    command.env_clear();
    command
}

fn assert_refusal(output: &Output) {
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert_eq!(
        output.stderr,
        b"AWG runtime not implemented; refusing to start\n"
    );
}

#[test]
fn version_reports_development_status() {
    let output = binary().arg("--version").output().expect("run binary");
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        output.stdout,
        format!(
            "awg-proxy {} (development scaffold)\n",
            env!("CARGO_PKG_VERSION")
        )
        .as_bytes()
    );
    assert!(output.stderr.is_empty());
}

#[test]
fn default_invocation_fails_closed() {
    assert_refusal(&binary().output().expect("run binary"));
}

#[test]
fn unknown_arguments_are_not_echoed() {
    let output = binary()
        .arg("--unknown")
        .arg("synthetic-secret-marker")
        .output()
        .expect("run binary");
    assert_refusal(&output);
}

#[test]
fn version_cannot_be_combined_with_other_arguments() {
    for args in [
        ["--version", "--version"],
        ["--version", "synthetic-secret-marker"],
        ["--unknown", "--version"],
    ] {
        let output = binary().args(args).output().expect("run binary");
        assert_refusal(&output);
    }
}

#[cfg(unix)]
#[test]
fn non_utf8_argument_fails_closed_without_echo() {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;

    let output = binary()
        .arg(OsString::from_vec(vec![0xff, 0x80]))
        .output()
        .expect("run binary");
    assert_refusal(&output);
}

#[test]
fn fixed_mvp_rejects_unsupported_environment_without_echoing_values() {
    let output = binary()
        .args(["--experimental-fixed", "127.0.0.1:1234", "127.0.0.1:0", "1"])
        .env("AWG_FB_H1", "synthetic-secret-marker")
        .output()
        .expect("run binary");
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert_eq!(
        output.stderr,
        b"fixed MVP refused: unsupported AWG environment field\n"
    );
}

#[test]
fn fixed_mvp_rejects_incomplete_arguments_and_unbounded_duration() {
    for args in [
        vec!["--experimental-fixed"],
        vec!["--experimental-fixed", "127.0.0.1:1234", "127.0.0.1:0", "0"],
        vec![
            "--experimental-fixed",
            "127.0.0.1:1234",
            "127.0.0.1:0",
            "3601",
        ],
    ] {
        let output = binary().args(args).output().expect("run binary");
        assert_eq!(output.status.code(), Some(1));
        assert!(output.stdout.is_empty());
        assert!(output.stderr.starts_with(b"fixed MVP refused: "));
    }
}

#[test]
fn server_mvp_rejects_duplicate_sources_before_binding() {
    let output = binary()
        .args([
            "--experimental-server",
            "127.0.0.1:0",
            "1",
            "127.0.0.1:1234",
            "127.0.0.1:1234",
        ])
        .output()
        .expect("run binary");
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert_eq!(
        output.stderr,
        b"server MVP refused: duplicate client address\n"
    );
}

#[test]
fn server_mvp_requires_server_mode_before_binding() {
    let output = binary()
        .args([
            "--experimental-server",
            "127.0.0.1:0",
            "1",
            "127.0.0.1:1234",
        ])
        .env("AWG_LISTEN", "127.0.0.1:1235")
        .env("AWG_REMOTE", "127.0.0.1:51820")
        .output()
        .expect("run binary");
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert_eq!(output.stderr, b"server MVP refused: server mode required\n");
}
