#![forbid(unsafe_code)]

use std::io::{self, Write};
use std::process::ExitCode;

fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1);
    let first = args.next();
    if first
        .as_deref()
        .is_some_and(|arg| arg == "--experimental-fixed")
    {
        return awg_proxy_rust::runtime::mvp::command(args);
    }
    if first
        .as_deref()
        .is_some_and(|arg| arg == "--experimental-server")
    {
        return awg_proxy_rust::runtime::mvp::server::command(args);
    }
    if first.as_deref().is_some_and(|arg| arg == "--version") && args.next().is_none() {
        let written = writeln!(
            io::stdout().lock(),
            "awg-proxy {} (development scaffold)",
            env!("CARGO_PKG_VERSION")
        );
        return if written.is_ok() {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        };
    }
    // A diagnostic write failure must not change the fail-closed exit status.
    let _ = awg_proxy_rust::write_startup_refusal(&mut io::stderr().lock());
    ExitCode::FAILURE
}
