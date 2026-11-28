//! Print the git command inventory as Markdown: which of git's commands the
//! corpus shows grft matching. Needs `GIT_BIN`, the git to list commands
//! from.

use std::process::ExitCode;

fn main() -> ExitCode {
    let git = match grft_compat_oracle::git_program() {
        Ok(Some(git)) => git,
        Ok(None) => {
            eprintln!("inventory: GIT_BIN must name a git that runs");
            return ExitCode::FAILURE;
        }
        Err(e) => {
            eprintln!("inventory: {e}");
            return ExitCode::FAILURE;
        }
    };
    match grft_compat_oracle::inventory::build(&git) {
        Ok(inventory) => {
            print!("{}", inventory.render());
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("inventory: {e}");
            ExitCode::FAILURE
        }
    }
}
