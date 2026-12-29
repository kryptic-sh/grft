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
    for (args, expected) in [
        (&[][..], "grft: usage is not implemented yet\n"),
        (&["status"], "grft: 'status' is not implemented yet\n"),
    ] {
        let out = grft(args);
        assert_eq!(out.status.code(), Some(1));
        assert_eq!(String::from_utf8(out.stderr).unwrap(), expected);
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
    assert_eq!(out.stderr, b"grft: '\xffx' is not implemented yet\n");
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
        .env("GIT_CONFIG_NOSYSTEM", "1")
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
        .env("GIT_CONFIG_NOSYSTEM", "1")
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

/// grft with `GRFT_GIT` set to what makes every command of git's fatal, to
/// show that the flags for packaging read no config.
fn grft_without_a_git(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_grft"))
        .args(args)
        .env_remove("GIT_CONFIG_NOSYSTEM")
        .env_remove("GIT_CONFIG_SYSTEM")
        .env_remove("GRFT_FINDING_EXEC_PATH")
        .env("GRFT_GIT", "git")
        .output()
        .unwrap()
}

#[test]
fn completions_print_a_script_for_every_shell() {
    for shell in ["bash", "zsh", "fish", "powershell", "elvish"] {
        let out = grft_without_a_git(&["--completions", shell]);
        assert!(out.status.success(), "{shell}");
        assert!(out.stderr.is_empty(), "{shell}");
        let script = String::from_utf8(out.stdout).unwrap();
        assert!(script.contains("cat-file"), "{shell}: {script}");
        assert!(script.contains("config"), "{shell}: {script}");
        assert!(script.contains("count-objects"), "{shell}: {script}");
        assert!(script.contains("describe"), "{shell}: {script}");
        assert!(script.contains("for-each-ref"), "{shell}: {script}");
        assert!(script.contains("log"), "{shell}: {script}");
        assert!(script.contains("ls-tree"), "{shell}: {script}");
        assert!(script.contains("merge-base"), "{shell}: {script}");
        assert!(script.contains("name-rev"), "{shell}: {script}");
        assert!(script.contains("rev-list"), "{shell}: {script}");
        assert!(script.contains("rev-parse"), "{shell}: {script}");
        assert!(script.contains("show"), "{shell}: {script}");
        assert!(script.contains("show-ref"), "{shell}: {script}");
        assert!(script.contains("symbolic-ref"), "{shell}: {script}");
        assert!(script.contains("verify-pack"), "{shell}: {script}");
    }
}

#[test]
fn man_prints_the_root_page() {
    let out = grft_without_a_git(&["--man"]);
    assert!(out.status.success());
    assert!(out.stderr.is_empty());
    let page = String::from_utf8(out.stdout).unwrap();
    assert!(page.starts_with(".ie "), "{page}");
    assert!(page.contains("\n.TH grft 1 "), "{page}");
}

#[test]
fn man_dir_writes_the_pages_and_says_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let out = grft_without_a_git(&["--man-dir", dir.path().to_str().unwrap()]);
    assert!(out.status.success());
    assert!(out.stdout.is_empty());
    assert!(out.stderr.is_empty());
    assert!(dir.path().join("grft-cat-file.1").is_file());
    assert!(dir.path().join("grft-config.1").is_file());
    assert!(dir.path().join("grft-count-objects.1").is_file());
    assert!(dir.path().join("grft-describe.1").is_file());
    assert!(dir.path().join("grft-for-each-ref.1").is_file());
    assert!(dir.path().join("grft-log.1").is_file());
    assert!(dir.path().join("grft-ls-tree.1").is_file());
    assert!(dir.path().join("grft-merge-base.1").is_file());
    assert!(dir.path().join("grft-name-rev.1").is_file());
    assert!(dir.path().join("grft-rev-list.1").is_file());
    assert!(dir.path().join("grft-rev-parse.1").is_file());
    assert!(dir.path().join("grft-show.1").is_file());
    assert!(dir.path().join("grft-show-ref.1").is_file());
    assert!(dir.path().join("grft-symbolic-ref.1").is_file());
    assert!(dir.path().join("grft-verify-pack.1").is_file());
}

#[test]
fn man_dir_that_is_not_a_directory_fails() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("missing");
    for target in [missing.to_str().unwrap(), ""] {
        let out = grft_without_a_git(&["--man-dir", target]);
        assert_eq!(out.status.code(), Some(1), "{target:?}");
        assert!(out.stdout.is_empty());
        let stderr = String::from_utf8(out.stderr).unwrap();
        assert!(
            stderr.starts_with(&format!("grft: cannot write man pages into '{target}': ")),
            "{stderr}"
        );
    }
    assert!(!missing.exists());
}

/// Anything more, or less, than a flag and its value is git's command line,
/// where these are unknown options.
#[test]
fn the_packaging_flags_are_taken_only_as_the_whole_line() {
    for args in [
        &["--man", "x"][..],
        &["--man", "--version"],
        &["--completions"],
        &["--completions", "tcsh"],
        &["--completions", "bash", "--man"],
        &["--man-dir"],
        &["-C", ".", "--man"],
    ] {
        let out = grft(args);
        assert_eq!(out.status.code(), Some(129), "{args:?}");
        assert!(out.stdout.is_empty(), "{args:?}");
        assert!(
            out.stderr.starts_with(b"unknown option: --"),
            "{args:?}: {:?}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}
