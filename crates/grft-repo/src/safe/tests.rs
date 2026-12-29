//! `safe.*` against git 2.56.1. Unless said otherwise, an outcome is what
//! `GIT_TEST_ASSUME_DIFFERENT_OWNER=1 git -c safe.directory=<value> -C r
//! rev-parse --git-dir` gave in a fresh `git init -q r`: `.git`, or the
//! dubious-ownership refusal.

use std::fs;
use std::path::Path;

use super::*;
use crate::discover::Options;
use crate::environment::Environment;
use crate::search::{
    Found,
    Location,
};

/// A repository made by `git init` at `<tmp>/r`, with `r/sub`, and the real
/// path of `<tmp>`.
fn repo() -> (tempfile::TempDir, Vec<u8>) {
    let dir = tempfile::tempdir().unwrap();
    let git = dir.path().join("r/.git");
    fs::create_dir_all(git.join("objects")).unwrap();
    fs::create_dir_all(git.join("refs")).unwrap();
    fs::create_dir_all(dir.path().join("r/sub")).unwrap();
    fs::create_dir_all(dir.path().join("home")).unwrap();
    fs::write(git.join("HEAD"), "ref: refs/heads/main\n").unwrap();
    fs::write(
        git.join("config"),
        "[core]\n\trepositoryformatversion = 0\n",
    )
    .unwrap();
    let real = path::from_os(&fs::canonicalize(dir.path()).unwrap());
    (dir, real)
}

/// Discovery from `<tmp>/<cwd>` as someone else's repository, with
/// these `-c` arguments and `HOME` at `<tmp>/home`.
#[cfg(unix)]
fn as_other(tmp: &[u8], cwd: &str, dash_c: &[&str]) -> crate::Discovery {
    let cwd = &[tmp, b"/", cwd.as_bytes()].concat();
    let mut parameters = None;
    for arg in dash_c {
        parameters = Some(grft_config::command_line::push_parameter(
            parameters.as_deref(),
            arg.as_bytes(),
        ));
    }
    let env = Environment::new(
        [("GIT_CONFIG_NOSYSTEM".into(), "1".into())],
        Ok(path::to_os(cwd).unwrap().into_owned()),
    );
    let mut opts = Options::from_env(&env).unwrap();
    opts.command_line = grft_config::command_line(None, |_| None, parameters.as_deref());
    opts.assume_different_owner = true;
    opts.ceiling_directories = Some(tmp.to_vec());
    opts.interpolation.home = Some([tmp, b"/home"].concat());
    crate::discover_with_warnings(&opts)
}

/// `.git`, or git's message, with the warnings before it.
#[cfg(unix)]
fn outcome(tmp: &[u8], cwd: &str, dash_c: &[&str]) -> (Vec<String>, String) {
    let found = as_other(tmp, cwd, dash_c);
    let warnings = found.warnings.iter().map(ToString::to_string).collect();
    let got = match found.result {
        Ok(repo) => String::from_utf8(repo.reported_git_dir().unwrap()).unwrap(),
        Err(e) => e.to_string(),
    };
    (warnings, got)
}

#[cfg(unix)]
fn refused(tmp: &[u8], dir: &str) -> String {
    let at = format!("{}/{dir}", String::from_utf8_lossy(tmp));
    format!(
        "detected dubious ownership in repository at '{at}'\nTo add an exception for this directory, call:\n\n\tgit config --global --add safe.directory {at}"
    )
}

#[cfg(unix)]
#[test]
#[cfg_attr(
    miri,
    ignore = "uses the real filesystem, which Miri's isolation keeps tests from"
)]
fn safe_directory_as_git_reads_it() {
    let (_d, tmp) = repo();
    let t = String::from_utf8(tmp.clone()).unwrap();
    std::os::unix::fs::symlink(format!("{t}/r"), format!("{t}/lr")).unwrap();
    let ok = ".git".to_owned();
    let no = refused(&tmp, "r");
    let c = |value: String| format!("safe.directory={value}");
    let cases: Vec<(Vec<String>, String)> = vec![
        (vec![c(format!("{t}/r"))], ok.clone()),
        (vec![c(format!("{t}/r/"))], ok.clone()),
        (vec![c(format!("{t}/r//"))], ok.clone()),
        (vec![c(format!("{t}//r"))], ok.clone()),
        (vec![c(format!("{t}/./r"))], ok.clone()),
        (vec![c(format!("{t}/lr"))], ok.clone()),
        (vec![c(format!("{t}/r/../r"))], ok.clone()),
        (vec![c(format!("{t}/R"))], no.clone()),
        (vec![c(format!("{t}/*"))], ok.clone()),
        (vec![c(format!("{t}//*"))], ok.clone()),
        (vec![c(format!("{t}/./*"))], ok.clone()),
        (vec![c(format!("{t}/r/*"))], no.clone()),
        (vec![c(format!("{t}*"))], no.clone()),
        (vec![c(format!("{t}/"))], no.clone()),
        (vec![c(format!("{t}/r*"))], no.clone()),
        (vec![c(format!("{t}/*/"))], no.clone()),
        (vec![c(format!("{t}/nope/*"))], no.clone()),
        (vec![c(format!("{t}/nope/../*"))], no.clone()),
        // `sub` is in `r`, not beside it, so the path does not resolve.
        (vec![c(format!("{t}/sub/../r"))], no.clone()),
        (vec![c("*".into())], ok.clone()),
        (vec![c("/*".into())], ok.clone()),
        (vec![c("//*".into())], ok.clone()),
        (vec![c(format!("{t}/r")), c(String::new())], no.clone()),
        (vec![c(String::new()), c(format!("{t}/r"))], ok.clone()),
        (vec![c("*".into()), c(String::new())], no.clone()),
        // No `=` empties the list as an empty value does.
        (
            vec![c(format!("{t}/r")), "safe.directory".into()],
            no.clone(),
        ),
        (
            vec!["safe.directory".into(), c(format!("{t}/r"))],
            ok.clone(),
        ),
        (vec![c(".".into())], ok.clone()),
        (vec![format!("Safe.Directory={t}/r")], ok.clone()),
        (vec![c("~/../r".into())], ok.clone()),
        (vec![c("~/../*".into())], ok.clone()),
        (vec![c("~".into())], no.clone()),
        (vec!["safe.bareRepository=bogus".into()], no.clone()),
    ];
    for (dash_c, want) in cases {
        let (warnings, got) = outcome(
            &tmp,
            "r",
            &dash_c.iter().map(String::as_str).collect::<Vec<_>>(),
        );
        assert_eq!(got, want, "{dash_c:?}");
        assert!(warnings.is_empty(), "{dash_c:?}: {warnings:?}");
    }
    // A link named `*` is followed before the `/*` is looked at:
    // `ln -s <tmp>/r e/'*'` takes `r` itself.
    fs::create_dir(format!("{t}/e")).unwrap();
    std::os::unix::fs::symlink(format!("{t}/r"), format!("{t}/e/*")).unwrap();
    assert_eq!(outcome(&tmp, "r", &[&c(format!("{t}/e/*"))]).1, ok);
    // `:(optional)` takes the path only if it exists, and skips it
    // quietly otherwise, relative or not; it is not `*` or a reset.
    fs::create_dir(format!("{t}/r/rel")).unwrap();
    fs::write(format!("{t}/r/*"), "").unwrap();
    for (value, want) in [
        (format!(":(optional){t}/r"), ok.clone()),
        (format!(":(optional){t}/r/"), ok.clone()),
        (format!(":(optional){t}/r/rel/.."), ok.clone()),
        (":(optional)~/../r".to_owned(), ok.clone()),
        (":(optional).".to_owned(), ok.clone()),
        (format!(":(optional){t}/nope"), no.clone()),
        (":(optional)nope".to_owned(), no.clone()),
        (format!(":(optional){t}/*"), no.clone()),
        (":(optional)".to_owned(), no.clone()),
        (format!(":(optional):(optional){t}/r"), no.clone()),
        (format!(":(Optional){t}/r"), no.clone()),
    ] {
        let (warnings, got) = outcome(&tmp, "r", &[&c(value.clone())]);
        assert_eq!(got, want, "{value}");
        let warned = value.starts_with(":(Optional)");
        assert_eq!(warnings.len(), usize::from(warned), "{value}: {warnings:?}");
    }
    let (_, got) = outcome(&tmp, "r", &[&c(format!("{t}/r")), &c(":(optional)".into())]);
    assert_eq!(got, ok, "an empty optional path is no reset");
    let (warnings, _) = outcome(&tmp, "r", &[&c(":(optional)rel".into())]);
    assert_eq!(warnings, ["safe.directory 'rel' not absolute"]);
    let (warnings, _) = outcome(&tmp, "r", &[&c(":(optional)*".into())]);
    assert_eq!(warnings, ["safe.directory '*' not absolute"]);
    fs::remove_file(format!("{t}/r/*")).unwrap();
    // Relative values are warned about and skipped, every one of them,
    // whatever came before.
    for value in ["*/", "**", "r", "..", "./", "nope", "nope/*", "./*", "../*"] {
        let (warnings, got) = outcome(&tmp, "r", &[&c(value.into())]);
        assert_eq!(got, no, "{value}");
        assert_eq!(warnings, [format!("safe.directory '{value}' not absolute")]);
    }
    let (warnings, got) = outcome(&tmp, "r", &[&c(format!("{t}/r")), "safe.directory=bogus"]);
    assert_eq!(
        (warnings, got),
        (
            vec!["safe.directory 'bogus' not absolute".into()],
            ok.clone()
        )
    );
    let (warnings, got) = outcome(&tmp, "r", &[&c(format!(" {t}/r"))]);
    assert_eq!(got, no);
    assert_eq!(warnings, [format!("safe.directory ' {t}/r' not absolute")]);
    // From a subdirectory the repository is still its work tree, but `.`
    // is where git is.
    assert_eq!(
        outcome(&tmp, "r/sub", &[&c(format!("{t}/r"))]).1,
        format!("{t}/r/.git")
    );
    assert_eq!(outcome(&tmp, "r/sub", &[&c(".".into())]).1, no);
    // Inside `.git`, the git dir is the repository.
    assert_eq!(
        outcome(&tmp, "r/.git", &[&c(format!("{t}/r"))]).1,
        refused(&tmp, "r/.git")
    );
    assert_eq!(outcome(&tmp, "r/.git", &[&c(format!("{t}/r/.git"))]).1, ".");
    assert_eq!(outcome(&tmp, "r/.git", &[&c(format!("{t}/r/*"))]).1, ".");
    assert_eq!(outcome(&tmp, "r/.git", &[&c(format!("{t}/r//*"))]).1, ".");
    assert_eq!(
        outcome(&tmp, "r/.git/refs", &[&c(format!("{t}/r/.git"))]).1,
        format!("{t}/r/.git")
    );
    assert_eq!(
        outcome(&tmp, "r/.git/refs", &[&c(".".into())]).1,
        refused(&tmp, "r/.git")
    );
}

/// `~nouser` and a `~` with no `HOME` stop git, wherever they are in the
/// list, after the warnings before them.
#[cfg(unix)]
#[test]
#[cfg_attr(
    miri,
    ignore = "uses the real filesystem, which Miri's isolation keeps tests from"
)]
fn a_user_dir_that_cannot_be_expanded_is_fatal() {
    let (_d, tmp) = repo();
    let t = String::from_utf8(tmp.clone()).unwrap();
    let ok = format!("safe.directory={t}/r");
    let bad = "safe.directory=~grft-no-such-user/x";
    let message = "failed to expand user dir in: '~grft-no-such-user/x'".to_owned();
    assert_eq!(outcome(&tmp, "r", &[bad, &ok]).1, message);
    assert_eq!(outcome(&tmp, "r", &[&ok, bad]).1, message);
    let (warnings, got) = outcome(&tmp, "r", &["safe.directory=rel", bad]);
    assert_eq!(
        (warnings, got),
        (vec!["safe.directory 'rel' not absolute".into()], message)
    );
    let no_home = Interpolation::default();
    assert_eq!(
        no_home.expand(b"~/x").unwrap_err().to_string(),
        "failed to expand user dir in: '~/x'"
    );
    let empty_home = Interpolation {
        home: Some(Vec::new()),
        runtime_prefix: None,
    };
    assert_eq!(empty_home.expand(b"~/x").unwrap(), b"/x");
}

/// `git -c a.b='<value>' config --type=path --get a.b`, with
/// `HOME=/h` and git's prefix `/usr`.
#[cfg(unix)]
#[test]
#[cfg_attr(miri, ignore = "calls getpwnam_r, a foreign function Miri cannot run")]
fn interpolation_as_git_expands_a_path() {
    let i = Interpolation {
        home: Some(b"/h".to_vec()),
        runtime_prefix: Some(b"/usr".to_vec()),
    };
    let cases: &[(&[u8], &[u8])] = &[
        (b"~", b"/h"),
        (b"~/", b"/h/"),
        (b"~/x", b"/h/x"),
        (b"%(prefix)/x", b"/usr/x"),
        (b"%(prefix)/", b"/usr/"),
        (b"%(prefix)x", b"%(prefix)x"),
        (b"%(prefix)", b"%(prefix)"),
        (b"./%(prefix)/", b"./%(prefix)/"),
        (b"/a/~", b"/a/~"),
    ];
    for &(value, want) in cases {
        assert_eq!(i.expand(value).unwrap(), want, "{value:?}");
    }
    let root = user::home_of(b"root").unwrap();
    assert_eq!(i.expand(b"~root/x").unwrap(), [&root[..], b"/x"].concat());
    assert_eq!(i.expand(b"~root").unwrap(), root);
    let unknown = Interpolation::default().expand(b"%(prefix)/x").unwrap_err();
    assert!(
        matches!(unknown, DiscoverError::NoRuntimePrefix(_)),
        "{unknown:?}"
    );
}

/// The refusal's advice, for a repository at `/t/x<c>y` (`mkdir` one per
/// character and `git init` it): plain for these, quoted for the rest.
#[test]
fn the_advice_quotes_the_path_as_git_does() {
    for c in ["+", ",", "-", ".", "/", ":", "=", "@", "_", "^", "A", "0"] {
        let p = format!("/t/x{c}y");
        assert_eq!(shell_word(p.as_bytes()), p.as_bytes(), "{c}");
    }
    for c in [
        "%", "~", "\"", "#", "$", "&", "(", "*", ";", "<", "?", "[", "\\", "`", "{", "|", " ", "é",
    ] {
        let p = format!("/t/x{c}y");
        assert_eq!(shell_word(p.as_bytes()), format!("'{p}'").as_bytes(), "{c}");
    }
    assert_eq!(shell_word(b"/t/x!y"), br"'/t/x'\!'y'");
    assert_eq!(shell_word(b"/t/x'y"), br"'/t/x'\''y'");
    assert_eq!(shell_word(b""), b"''");
}

#[test]
fn bare_repositories_git_takes_without_being_told() {
    for taken in [
        "/p/x/.git",
        "/p/i/x.git/.git",
        "/p/d/.git/worktrees/w",
        "/p/e/.git/worktrees/w/x",
        "/p/f/.git/modules/m",
        "/p/k/.git/modules/a/b/c",
        "/p/q/x/.git/worktrees/w/.git/y",
    ] {
        assert!(bare_allowed(taken.as_bytes()), "{taken}");
    }
    for refused in [
        "/p/b.git",
        "/p/a/.git/bar",
        "/p/b/.git/x/y/z.git",
        "/p/c/.gitx/b",
        "/p/g/worktrees/w",
        "/p/h/.GIT/b",
        "/p/.git/k",
        "/p/l/.git/worktreesx/w",
        "/p/m/.git/worktrees",
        "/p/n/.git/modules",
        "/p/o/.git/x/worktrees/w",
        "/p/p/.git/x/modules/w",
        "/p/s/.git/worktrees/",
    ] {
        assert!(!bare_allowed(refused.as_bytes()), "{refused}");
    }
}

/// `git -c safe.bareRepository=<value> -C b.git rev-parse --git-dir` in a
/// bare repository.
#[test]
#[cfg_attr(
    miri,
    ignore = "uses the real filesystem, which Miri's isolation keeps tests from"
)]
fn safe_bare_repository_as_git_reads_it() {
    let dir = tempfile::tempdir().unwrap();
    let bare = dir.path().join("b.git");
    for sub in ["objects", "refs/sub"] {
        fs::create_dir_all(bare.join(sub)).unwrap();
    }
    fs::write(bare.join("HEAD"), "ref: refs/heads/main\n").unwrap();
    fs::write(bare.join("config"), "[core]\n\tbare = true\n").unwrap();
    let real = path::from_os(&fs::canonicalize(&bare).unwrap());
    let shown = String::from_utf8(real.clone()).unwrap();
    let run = |cwd: &Path, dash_c: &[&str]| {
        let mut parameters = None;
        for arg in dash_c {
            parameters = Some(grft_config::command_line::push_parameter(
                parameters.as_deref(),
                arg.as_bytes(),
            ));
        }
        let env = Environment::new(
            [("GIT_CONFIG_NOSYSTEM".into(), "1".into())],
            Ok(cwd.to_path_buf()),
        );
        let mut opts = Options::from_env(&env).unwrap();
        opts.command_line = grft_config::command_line(None, |_| None, parameters.as_deref());
        opts.ceiling_directories = Some(path::from_os(dir.path()));
        crate::discover(&opts).map_or_else(
            |e| e.to_string(),
            |r| String::from_utf8(r.reported_git_dir().unwrap()).unwrap(),
        )
    };
    let explicit =
        format!("cannot use bare repository '{shown}' (safe.bareRepository is 'explicit')");
    let unparsed = "unable to parse 'safe.barerepository' from command-line config".to_owned();
    let x = "safe.bareRepository=explicit";
    assert_eq!(run(&bare, &[x]), explicit);
    assert_eq!(run(&bare.join("refs/sub"), &[x]), explicit);
    assert_eq!(run(&bare, &[]), ".");
    assert_eq!(run(&bare, &["safe.bareRepository=all"]), ".");
    assert_eq!(run(&bare, &[x, "safe.bareRepository=all"]), ".");
    for bad in [
        &["safe.bareRepository=bogus"][..],
        &["safe.bareRepository=Explicit"],
        &["safe.bareRepository="],
        &[x, "safe.bareRepository=bogus"],
        &["safe.bareRepository=bogus", "safe.bareRepository=all"],
        // git crashes here; grft refuses it.
        &["safe.bareRepository"],
    ] {
        assert_eq!(run(&bare, bad), unparsed, "{bad:?}");
    }
    // The command line's config is read whole first: `-c foo` wins.
    assert_eq!(
        run(&bare, &["foo", x]),
        "unable to parse command-line config"
    );
    // Before the ownership check, which `safe.directory` passes.
    assert_eq!(
        run(&bare, &[&format!("safe.directory={shown}"), x]),
        explicit
    );
    // The repository's own config is not protected and is not read.
    fs::write(
        bare.join("config"),
        "[core]\n\tbare = true\n[safe]\n\tbareRepository = explicit\n",
    )
    .unwrap();
    assert_eq!(run(&bare, &[]), ".");
}

/// `GIT_TEST_ASSUME_DIFFERENT_OWNER=maybe` fails only where git reads it:
/// at the ownership check of a repository the search found, after the
/// bare check.
#[test]
#[cfg_attr(
    miri,
    ignore = "uses the real filesystem, which Miri's isolation keeps tests from"
)]
fn the_test_knob_is_read_where_git_reads_it() {
    let (_d, tmp) = repo();
    let cwd = path::to_os(&[&tmp[..], b"/r"].concat())
        .unwrap()
        .into_owned();
    let mut env = Environment::new([("GIT_CONFIG_NOSYSTEM".into(), "1".into())], Ok(cwd));
    env.set_var(vars::GIT_TEST_ASSUME_DIFFERENT_OWNER, "maybe");
    let opts = Options::from_env(&env).unwrap();
    assert_eq!(
        crate::discover(&opts).unwrap_err().to_string(),
        "bad boolean environment value 'maybe' for 'GIT_TEST_ASSUME_DIFFERENT_OWNER'"
    );
    let named = Options {
        git_dir: Some(b".git".to_vec()),
        ..opts
    };
    assert!(crate::discover(&named).is_ok());
}

/// Every path git checks the ownership of, and only those, as
/// `ensure_valid_ownership` is documented to check them (git 2.30.5's
/// release notes: the work tree, the git dir, and the `.git` file if there
/// is one): the check asks about each in turn, and a path the user does
/// not own refuses the repository.
#[test]
fn each_path_git_checks_is_checked() {
    let opts = Options::new(Path::new("/"));
    let location = |found, dir: &str, git_dir: &str| Location {
        found,
        dir: dir.as_bytes().to_vec(),
        git_dir: git_dir.as_bytes().to_vec(),
    };
    let cases = [
        (location(Found::DotGit, "/w", ".git"), vec!["/w", "/w/.git"]),
        (
            location(Found::Gitfile, "/w", "/elsewhere/g"),
            vec!["/w/.git", "/w", "/elsewhere/g"],
        ),
        (location(Found::ItSelf, "/b.git", "."), vec!["/b.git"]),
    ];
    for (location, paths) in cases {
        let mut asked = Vec::new();
        let result = check_with(&opts, b"/", &location, &mut Vec::new(), |p, _, _| {
            asked.push(String::from_utf8(p.to_vec()).unwrap());
            true
        });
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(asked, paths);
        for refused in &paths {
            let result = check_with(&opts, b"/", &location, &mut Vec::new(), |p, _, _| {
                p != refused.as_bytes()
            });
            match result {
                Err(DiscoverError::DubiousOwnership { path, .. }) => {
                    assert_eq!(path, location.dir, "{refused}");
                }
                other => panic!("{refused}: {other:?}"),
            }
        }
    }
}

/// `Options::from_env` reads the protected configuration where the
/// environment puts it, as git does: `safe.bareRepository = explicit` in
/// `~/.gitconfig` refuses a bare repository; `without_config_files` opts
/// out of it.
#[test]
#[cfg_attr(
    miri,
    ignore = "uses the real filesystem, which Miri's isolation keeps tests from"
)]
fn options_from_the_environment_read_the_global_file() {
    let dir = tempfile::tempdir().unwrap();
    let bare = dir.path().join("b.git");
    for sub in ["objects", "refs"] {
        fs::create_dir_all(bare.join(sub)).unwrap();
    }
    fs::write(bare.join("HEAD"), "ref: refs/heads/main\n").unwrap();
    fs::write(bare.join("config"), "[core]\n\tbare = true\n").unwrap();
    let home = dir.path().join("home");
    fs::create_dir(&home).unwrap();
    fs::write(
        home.join(".gitconfig"),
        "[safe]\n\tbareRepository = explicit\n",
    )
    .unwrap();
    let env = Environment::new(
        [
            ("HOME".into(), home.into_os_string()),
            ("GIT_CONFIG_NOSYSTEM".into(), "1".into()),
        ],
        Ok(bare.clone()),
    );
    let opts = Options::from_env(&env).unwrap();
    let err = crate::discover(&opts).unwrap_err();
    assert!(
        matches!(err, DiscoverError::BareRepositoryNotAllowed(_)),
        "{err:?}"
    );
    assert!(crate::discover(&opts.without_config_files()).is_ok());
    let system = Options::from_env(&Environment::new([], Ok(bare))).unwrap();
    assert_eq!(
        system.locations.system.as_deref(),
        crate::config::PLATFORM_SYSTEM_CONFIG
    );
}

/// A value stepping out of a directory that is not there: git 2.56.1 on
/// Linux resolves it step by step and finds no `<tmp>/nope`, so it takes
/// nothing; Git for Windows takes `<tmp>/nope/../r` for `<tmp>/r` (the
/// oracle's `safe_directory_that_does_not_match`), but nothing for a value
/// that cannot be opened collapsed (`<tmp>/nope/../*`, or one ending in a
/// missing part). Run for both platforms' rules here.
#[test]
#[cfg_attr(
    miri,
    ignore = "uses the real filesystem, which Miri's isolation keeps tests from"
)]
fn a_value_through_a_missing_directory() {
    let (_d, tmp) = repo();
    let dir = [&tmp[..], b"/r"].concat();
    let at = |tail: &str| [&tmp[..], tail.as_bytes()].concat();
    for windows in [false, true] {
        let takes = |value: &[u8]| matches_entry_as(&dir, &tmp, value, windows);
        assert_eq!(takes(&at("/nope/../r")), windows, "{windows}");
        assert!(takes(&at("/r/sub/../../r")), "{windows}");
        assert!(takes(&at("/r")), "{windows}");
        // Never trusting more than the steps would.
        assert!(!takes(&at("/nope/../*")), "{windows}");
        assert!(!takes(&at("/nope/../missing")), "{windows}");
        assert!(!takes(&at("/r/../missing")), "{windows}");
        assert!(!takes(&at("/r/sub/../*")), "{windows}");
    }
}

#[test]
fn safe_settings_with_a_name_cut_at_a_nul() {
    let load = |data: &[u8]| -> Vec<Loaded> {
        grft_config::ConfigFile::parse(data, Path::new(".gitconfig"))
            .unwrap()
            .entries()
            .iter()
            .cloned()
            .map(|entry| Loaded {
                entry,
                scope: config::Scope::Command,
                file: Some(b".gitconfig".to_vec()),
            })
            .collect()
    };

    // `safe.bareRepository` matches case-insensitively even standalone,
    // reporting the standalone casing when not attached to an earlier key
    // and the lowercased key when attached.
    assert_eq!(
        BarePolicy::read(&load(b"[safe \"BareRepository\0\"]\n\ty = explicit\n")).unwrap(),
        BarePolicy::Explicit
    );
    let err = BarePolicy::read(&load(b"[safe \"BareRepository\0\"]\n\ty = bogus\n")).unwrap_err();
    assert_eq!(
        err.to_string(),
        "bad config variable 'safe.BareRepository' in file '.gitconfig' at line 2"
    );
    assert_eq!(
        BarePolicy::read(&load(
            b"[safe]\n\tbareRepository = all\n[safe \"BareRepository\0\"]\n\ty = explicit\n"
        ))
        .unwrap(),
        BarePolicy::Explicit
    );
    let err = BarePolicy::read(&load(
        b"[safe]\n\tbareRepository = all\n[safe \"BareRepository\0\"]\n\ty = bogus\n",
    ))
    .unwrap_err();
    assert_eq!(
        err.to_string(),
        "bad config variable 'safe.barerepository' in file '.gitconfig' at line 4"
    );

    // `safe.directory` ignores a standalone mixed-case NUL-cut name and
    // attaches it only when `safe.directory` was already set.
    let cx = Interpolation::default();
    let mut warnings = Vec::new();
    assert!(
        !safe_directory(
            b"/repo",
            b"/",
            &load(b"[safe \"Directory\0\"]\n\ty = *\n"),
            &cx,
            &mut warnings,
        )
        .unwrap()
    );
    assert!(
        safe_directory(
            b"/repo",
            b"/",
            &load(b"[safe]\n\tdirectory =\n[safe \"Directory\0\"]\n\ty = *\n"),
            &cx,
            &mut warnings,
        )
        .unwrap()
    );
    assert!(
        !safe_directory(
            b"/repo",
            b"/",
            &load(b"[safe]\n\tdirectory = *\n[safe \"Directory\0\"]\n\ty =\n"),
            &cx,
            &mut warnings,
        )
        .unwrap()
    );
    assert!(warnings.is_empty());
}
