//! The `grft` command line: argv, the environment and the standard streams
//! handed to [`grft_command::run`], whose answer is the exit code.

use std::process::ExitCode;

fn main() -> ExitCode {
    let env = grft_command::Environment::from_process();
    let code = grft_command::run(
        std::env::args_os(),
        &env,
        &mut std::io::stdout().lock(),
        &mut std::io::stderr().lock(),
    );
    ExitCode::from(code)
}
