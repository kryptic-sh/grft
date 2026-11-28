//! The `grft` command line: argv, the environment and the standard streams
//! handed to [`grft_command::run`], whose answer is the exit code.

use std::io::{BufWriter, IsTerminal, Write};
use std::process::ExitCode;

fn main() -> ExitCode {
    let env = grft_command::Environment::from_process();
    let stdout = std::io::stdout();
    let mut stderr = std::io::stderr().lock();
    // As C's stdio does for git: stdout is written a line at a time to a
    // terminal, and in blocks otherwise, so a message on stderr comes
    // before output still buffered when both go to one pipe.
    let code = if stdout.is_terminal() {
        grft_command::run(std::env::args_os(), &env, &mut stdout.lock(), &mut stderr)
    } else {
        let mut out = BufWriter::new(stdout.lock());
        let code = grft_command::run(std::env::args_os(), &env, &mut out, &mut stderr);
        // A stdout that cannot take the output changes nothing, as in git.
        let _ = out.flush();
        code
    };
    ExitCode::from(code)
}
