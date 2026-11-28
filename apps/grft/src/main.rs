//! The `grft` command line. No git command is implemented yet: `--version`
//! prints the version, `--exec-path` the exec path, and everything else
//! exits with an error saying so.

use std::io::Write;
use std::process::ExitCode;

/// git's exit code for a fatal error.
const FATAL: u8 = 128;

fn main() -> ExitCode {
    match std::env::args().nth(1).as_deref() {
        Some("--version" | "-v" | "version") => {
            println!("{}", grft_core::version_line());
            ExitCode::SUCCESS
        }
        // git reads any `--exec-path` not followed by `=` as the query, so
        // `--exec-pathfoo` prints the exec path too. `--exec-path=<dir>` sets
        // it for a command, which grft does not run yet.
        Some(arg)
            if arg
                .strip_prefix("--exec-path")
                .is_some_and(|rest| !rest.starts_with('=')) =>
        {
            match grft_core::exec_path::exec_path() {
                Ok(mut dir) => {
                    dir.push(b'\n');
                    // git exits 0 without a word when stdout cannot take the
                    // line (a full disk, a closed pipe), so the write's
                    // result decides nothing here either.
                    let _ = std::io::stdout().write_all(&dir);
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("fatal: {e}");
                    ExitCode::from(FATAL)
                }
            }
        }
        _ => {
            eprintln!("grft: no git commands are implemented yet");
            ExitCode::FAILURE
        }
    }
}
