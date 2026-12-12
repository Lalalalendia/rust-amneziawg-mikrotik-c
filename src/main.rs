#![forbid(unsafe_code)]

use std::process::ExitCode;

fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1);
    if args.next().is_some_and(|arg| arg == "--version") && args.next().is_none() {
        println!(
            "awg-proxy {} (development scaffold)",
            env!("CARGO_PKG_VERSION")
        );
        return ExitCode::SUCCESS;
    }
    eprintln!("AWG runtime not implemented; refusing to start");
    ExitCode::FAILURE
}
