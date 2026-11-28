//! Print the git command inventory as Markdown: which of git's commands the
//! corpus shows grft matching. Needs `GIT_BIN`, the git to list commands
//! from.

use std::process::ExitCode;

fn main() -> ExitCode {
    let Some(git) = grft_compat_oracle::git_program() else {
        eprintln!("inventory: GIT_BIN must name a git that runs");
        return ExitCode::FAILURE;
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
