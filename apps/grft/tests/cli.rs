//! The `grft` binary as a user runs it. Building this test also builds the
//! binary into the target directory, where `grft-compat-oracle` finds it.

use std::process::Command;

fn grft(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_grft"))
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn version_prints_the_version() {
    for flag in ["--version", "-v", "version"] {
        let out = grft(&[flag]);
        assert!(out.status.success());
        assert_eq!(
            String::from_utf8(out.stdout).unwrap(),
            format!(
                "git version {} (grft {})\n",
                grft_core::GIT_VERSION,
                env!("CARGO_PKG_VERSION")
            )
        );
    }
}

#[test]
fn anything_else_is_refused() {
    for args in [&[][..], &["status"]] {
        let out = grft(args);
        assert_eq!(out.status.code(), Some(1));
        assert_eq!(
            String::from_utf8(out.stderr).unwrap(),
            "grft: no git commands are implemented yet\n"
        );
    }
}
