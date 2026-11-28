//! The `grft` command line. No git command is implemented yet: `--version`
//! prints the version, and everything else exits with an error saying so.

use std::process::ExitCode;

fn main() -> ExitCode {
    match std::env::args().nth(1).as_deref() {
        Some("--version" | "-v" | "version") => {
            println!("{}", grft_core::version_line());
            ExitCode::SUCCESS
        }
        _ => {
            eprintln!("grft: no git commands are implemented yet");
            ExitCode::FAILURE
        }
    }
}
