//! What a side left behind, as text two sides can be compared by.
//!
//! The repository is read back with real git on both sides, by its logical
//! content: refs, reflogs, every object, the index, the config file and
//! `fsck`. Raw object and pack bytes are not compared, since zlib output and
//! delta choices legitimately differ between implementations. The files
//! outside `.git` are compared as they are.

use std::fmt::{
    self,
    Write as _,
};
use std::fs;
use std::path::Path;

use crate::process;
use crate::sandbox::Sandbox;

/// Read the state of `sandbox` with the real `git`.
pub fn take(sandbox: &Sandbox, git: &Path) -> Result<String, String> {
    let mut out = String::new();
    let bare = repository(sandbox, git, &mut out)?;
    for (name, root) in sandbox.roots() {
        if name == "work" && bare {
            // A bare repository's directory is all git internals, already
            // compared by content above.
            continue;
        }
        put(&mut out, format_args!("== files in {name}\n"));
        walk(&root, "", &mut out)?;
    }
    Ok(out)
}

/// Append the repository's state, if the work directory is in one, and say
/// whether it is bare.
fn repository(sandbox: &Sandbox, git: &Path, out: &mut String) -> Result<bool, String> {
    let probe = read(sandbox, git, &["rev-parse", "--is-bare-repository"])?;
    if probe.code != Some(0) {
        out.push_str("== not in a repository\n");
        return Ok(false);
    }
    let bare = probe.stdout.starts_with(b"true");

    for args in [
        &["symbolic-ref", "-q", "HEAD"][..],
        &["rev-parse", "-q", "--verify", "HEAD"],
        &[
            "for-each-ref",
            "--format=%(refname) %(objecttype) %(objectname) %(symref)",
        ],
        &["cat-file", "--batch-all-objects", "--batch"],
        &["fsck", "--strict", "--no-progress"],
    ] {
        section(sandbox, git, args, out)?;
    }
    if !bare {
        section(sandbox, git, &["ls-files", "--stage"], out)?;
    }

    let reflogs = read(sandbox, git, &["reflog", "list"])?;
    for name in String::from_utf8_lossy(&reflogs.stdout).lines() {
        section(
            sandbox,
            git,
            &[
                "reflog",
                "show",
                "--no-abbrev-commit",
                "--date=raw",
                "--format=%gd %H %gn <%ge> %gs",
                name,
                "--",
            ],
            out,
        )?;
    }

    let git_dir = read(sandbox, git, &["rev-parse", "--absolute-git-dir"])?;
    let git_dir = String::from_utf8_lossy(&git_dir.stdout);
    let config = Path::new(git_dir.trim_end()).join("config");
    out.push_str("== config\n");
    match fs::read(&config) {
        Ok(bytes) => push_lines(out, &bytes),
        Err(e) => put(out, format_args!("unreadable: {}\n", e.kind())),
    }
    Ok(bare)
}

/// Run git with `args` and append what it said under a heading.
fn section(sandbox: &Sandbox, git: &Path, args: &[&str], out: &mut String) -> Result<(), String> {
    let output = read(sandbox, git, args)?;
    put(
        out,
        format_args!(
            "== git {} (exit {})\n",
            args.join(" "),
            output.status_text()
        ),
    );
    push_lines(out, &output.stdout);
    if !output.stderr.is_empty() {
        out.push_str("-- stderr\n");
        push_lines(out, &output.stderr);
    }
    Ok(())
}

/// Run git with `args`, taking no locks it can do without, so reading the
/// state does not change it (as `status` refreshing the index would).
fn read(sandbox: &Sandbox, git: &Path, args: &[&str]) -> Result<process::Output, String> {
    let args: Vec<String> = args.iter().map(|&arg| arg.to_owned()).collect();
    let mut command = sandbox.command(git, &args);
    command.env("GIT_OPTIONAL_LOCKS", "0");
    process::run(&mut command, None)
}

/// Append each file, directory and link under `dir`, in name order, skipping
/// `.git` directories (compared by content instead).
fn walk(dir: &Path, prefix: &str, out: &mut String) -> Result<(), String> {
    let err = |path: &Path, e: std::io::Error| format!("{}: {e}", path.display());
    let mut entries = fs::read_dir(dir)
        .map_err(|e| err(dir, e))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| err(dir, e))?;
    entries.sort_by_key(fs::DirEntry::file_name);
    for entry in entries {
        let path = entry.path();
        let name = entry.file_name();
        let rel = format!("{prefix}{}", name.as_encoded_bytes().escape_ascii());
        let kind = entry.file_type().map_err(|e| err(&path, e))?;
        if kind.is_dir() {
            if name == ".git" {
                continue;
            }
            put(out, format_args!("dir {rel}/\n"));
            walk(&path, &format!("{rel}/"), out)?;
        } else if kind.is_symlink() {
            let target = fs::read_link(&path).map_err(|e| err(&path, e))?;
            put(
                out,
                format_args!(
                    "link {rel} -> {}\n",
                    target.as_os_str().as_encoded_bytes().escape_ascii()
                ),
            );
        } else {
            let mode = if executable(&path).map_err(|e| err(&path, e))? {
                "755"
            } else {
                "644"
            };
            let bytes = fs::read(&path).map_err(|e| err(&path, e))?;
            put(
                out,
                format_args!("file {rel} {mode} {}\n", bytes.escape_ascii()),
            );
        }
    }
    Ok(())
}

#[cfg(unix)]
fn executable(path: &Path) -> std::io::Result<bool> {
    use std::os::unix::fs::PermissionsExt;
    Ok(fs::metadata(path)?.permissions().mode() & 0o111 != 0)
}

/// Windows files carry no executable bit; git there records none either.
#[cfg(windows)]
fn executable(_path: &Path) -> std::io::Result<bool> {
    Ok(false)
}

/// Append `bytes` line by line, each escaped so binary content stays one
/// readable line, and a missing final newline said so.
fn push_lines(out: &mut String, bytes: &[u8]) {
    for line in bytes.split_inclusive(|&b| b == b'\n') {
        match line.strip_suffix(b"\n") {
            Some(line) => put(out, format_args!("{}\n", line.escape_ascii())),
            None => put(out, format_args!("{} (no newline)\n", line.escape_ascii())),
        }
    }
}

fn put(out: &mut String, text: fmt::Arguments<'_>) {
    out.write_fmt(text)
        .expect("writing to a String does not fail");
}
