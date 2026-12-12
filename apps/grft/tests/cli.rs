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

/// git exits 0 and says nothing when it cannot write the line.
#[cfg(target_os = "linux")]
#[test]
fn version_to_a_full_disk_still_succeeds() {
    let full = std::fs::OpenOptions::new()
        .write(true)
        .open("/dev/full")
        .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_grft"))
        .arg("--version")
        .stdout(full)
        .stderr(std::process::Stdio::piped())
        .output()
        .unwrap();
    assert!(out.status.success());
    assert!(
        out.stderr.is_empty(),
        "{:?}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// An argument git takes as bytes is no panic.
#[cfg(unix)]
#[test]
fn an_argument_that_is_not_unicode_is_refused_not_a_panic() {
    use std::os::unix::ffi::OsStrExt;
    let out = Command::new(env!("CARGO_BIN_EXE_grft"))
        .arg(std::ffi::OsStr::from_bytes(b"\xffx"))
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        String::from_utf8(out.stderr).unwrap(),
        "grft: no git commands are implemented yet\n"
    );
}

#[test]
fn exec_path_prints_git_exec_path() {
    let out = Command::new(env!("CARGO_BIN_EXE_grft"))
        .arg("--exec-path")
        .env("GIT_EXEC_PATH", "/x")
        .output()
        .unwrap();
    assert!(out.status.success());
    assert_eq!(String::from_utf8(out.stdout).unwrap(), "/x\n");
    assert!(out.stderr.is_empty());
}

#[test]
fn exec_path_with_anything_but_an_equals_sign_after_it_is_the_query() {
    let out = Command::new(env!("CARGO_BIN_EXE_grft"))
        .arg("--exec-pathfoo")
        .env("GIT_EXEC_PATH", "/x")
        .output()
        .unwrap();
    assert!(out.status.success());
    assert_eq!(String::from_utf8(out.stdout).unwrap(), "/x\n");
}

#[test]
fn exec_path_with_a_value_is_not_the_query() {
    let out = Command::new(env!("CARGO_BIN_EXE_grft"))
        .arg("--exec-path=/y")
        .env("GIT_EXEC_PATH", "/x")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(out.stdout.is_empty());
}

/// git exits 0 and says nothing when it cannot write the line.
#[cfg(target_os = "linux")]
#[test]
fn exec_path_to_a_full_disk_still_succeeds() {
    let full = std::fs::OpenOptions::new()
        .write(true)
        .open("/dev/full")
        .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_grft"))
        .arg("--exec-path")
        .env("GIT_EXEC_PATH", "/x")
        .stdout(full)
        .stderr(std::process::Stdio::piped())
        .output()
        .unwrap();
    assert!(out.status.success());
    assert!(
        out.stderr.is_empty(),
        "{:?}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn exec_path_without_a_git_is_fatal() {
    let out = Command::new(env!("CARGO_BIN_EXE_grft"))
        .arg("--exec-path")
        .env_remove("GIT_EXEC_PATH")
        .env_remove("GRFT_FINDING_EXEC_PATH")
        .env("GRFT_GIT", "git")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(128));
    assert!(out.stdout.is_empty());
    assert_eq!(
        String::from_utf8(out.stderr).unwrap(),
        "fatal: GRFT_GIT must name git by its absolute path, not 'git'\n"
    );
}

#[test]
fn exec_path_through_grft_itself_is_fatal() {
    let grft = env!("CARGO_BIN_EXE_grft");
    let out = Command::new(grft)
        .arg("--exec-path")
        .env_remove("GIT_EXEC_PATH")
        .env_remove("GRFT_FINDING_EXEC_PATH")
        .env("GRFT_GIT", grft)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(128));
    assert!(out.stdout.is_empty());
    assert_eq!(
        String::from_utf8(out.stderr).unwrap(),
        format!("fatal: GRFT_GIT names grft itself ('{grft}'), not git\n")
    );
}

/// A copy of grft named as git is not grft by its path, so the variable
/// grft sets on the git it runs is what stops it running itself again.
#[test]
fn exec_path_through_a_copy_of_grft_is_fatal() {
    let copy = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("grft-copy-as-git{}", std::env::consts::EXE_SUFFIX));
    std::fs::copy(env!("CARGO_BIN_EXE_grft"), &copy).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_grft"))
        .arg("--exec-path")
        .env_remove("GIT_EXEC_PATH")
        .env_remove("GRFT_FINDING_EXEC_PATH")
        // No system file to ask the copy for, which would fail first (the
        // next test).
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GRFT_GIT", &copy)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(128));
    assert!(out.stdout.is_empty());
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert!(
        stderr.starts_with(
            "fatal: GRFT_FINDING_EXEC_PATH is set, so grft will not run git again: either GRFT_GIT names a copy of grft, or the variable was left set\nfatal: '"
        ),
        "{stderr}"
    );
}

/// Asked for the system config file, a copy of grft answers nothing (it
/// does not ask again: the guard), and every command fails naming the
/// query and what it needs.
#[test]
fn a_copy_of_grft_cannot_say_where_the_system_file_is() {
    let copy = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("grft-copy-for-var{}", std::env::consts::EXE_SUFFIX));
    std::fs::copy(env!("CARGO_BIN_EXE_grft"), &copy).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_grft"))
        .arg("--version")
        .env_remove("GIT_CONFIG_NOSYSTEM")
        .env_remove("GIT_CONFIG_SYSTEM")
        .env_remove("GRFT_FINDING_EXEC_PATH")
        .env("GRFT_GIT", &copy)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(128));
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert!(
        stderr.contains("var GIT_CONFIG_SYSTEM' failed (")
            && stderr.ends_with(
                "): grft asks git for its system config file this way, which needs git 2.42 or later\n"
            ),
        "{stderr}"
    );
}
