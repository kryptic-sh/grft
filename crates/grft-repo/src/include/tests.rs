//! Includes against git 2.56.1. Each outcome is what `git config
//! --show-origin --get-all t.v` (or, for an error, any command) gave with
//! the same files in `~/.gitconfig` and around it.

use std::fs;

use super::*;

/// What reading a directory as a config file says: Windows opens none,
/// and Git for Windows says so.
const IS_A_DIRECTORY: &str = if cfg!(windows) {
    "Permission denied"
} else {
    "Is a directory"
};

/// A directory for config files, by its real path.
fn dir() -> (tempfile::TempDir, Vec<u8>) {
    let dir = tempfile::tempdir().unwrap();
    let real = path::from_os(&fs::canonicalize(dir.path()).unwrap());
    (dir, real)
}

fn write(root: &[u8], name: &str, data: &str) {
    let p = path::to_os(&[root, b"/", name.as_bytes()].concat())
        .unwrap()
        .into_owned();
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, data).unwrap();
}

fn file_source(root: &[u8], name: &str) -> Source {
    let name = [root, b"/", name.as_bytes()].concat();
    let file = ConfigFile::read(&path::to_os(&name).unwrap());
    Source::File {
        scope: Scope::Global,
        name,
        file,
    }
}

fn cx(root: &[u8], repo: Option<RepoContext>) -> IncludeContext {
    IncludeContext {
        follow: true,
        cwd: root.to_vec(),
        interpolation: Interpolation {
            home: Some([root, b"/home"].concat()),
            runtime_prefix: None,
        },
        repo,
    }
}

/// Every `t.v`, each as `<file>\t<value>` with the file as git names it.
fn values(sources: &[Source], cx: &IncludeContext) -> Result<Vec<String>, String> {
    let mut warnings = Vec::new();
    let (loaded, _) = read(sources, cx, &mut warnings).map_err(|e| {
        let mut out: Vec<String> = warnings
            .iter()
            .map(|w| format!("{}: {w}", w.level()))
            .collect();
        out.extend(e.errors().into_iter().map(|l| format!("error: {l}")));
        out.push(format!("fatal: {e}"));
        out.join("\n")
    })?;
    Ok(loaded
        .iter()
        .filter(|l| l.entry.name() == b"t.v")
        .map(|l| {
            format!(
                "{}\t{}",
                String::from_utf8_lossy(l.file.as_deref().unwrap_or(b"command line")),
                String::from_utf8_lossy(l.entry.value().unwrap_or_default())
            )
        })
        .collect())
}

/// A command-line source of these `-c` arguments.
fn command_line(args: &[&str]) -> Source {
    let mut parameters = None;
    for arg in args {
        parameters = Some(grft_config::command_line::push_parameter(
            parameters.as_deref(),
            arg.as_bytes(),
        ));
    }
    Source::CommandLine(grft_config::command_line(
        None,
        |_| None,
        parameters.as_deref(),
    ))
}

/// What reading `sources` printed, as `<level>: <message>` lines, and how
/// many `t.v` it found.
fn printed(sources: &[Source], cx: &IncludeContext) -> (Vec<String>, usize) {
    let mut warnings = Vec::new();
    let loaded = read(sources, cx, &mut warnings).map(|(loaded, _)| loaded);
    let found = loaded.map_or(0, |l| l.iter().filter(|l| l.entry.name() == b"t.v").count());
    let lines = warnings
        .iter()
        .map(|w| format!("{}: {w}", w.level()))
        .collect();
    (lines, found)
}

#[test]
#[cfg_attr(
    miri,
    ignore = "uses the real filesystem, which Miri's isolation keeps tests from"
)]
fn include_paths_as_git_takes_them() {
    let (_d, root) = dir();
    let r = String::from_utf8(root.clone()).unwrap();
    write(&root, "inc/a", "[t]\n\tv = inc\n");
    let global = |data: &str| {
        write(&root, "home/.gitconfig", data);
        values(&[file_source(&root, "home/.gitconfig")], &cx(&root, None))
    };
    // Relative to the including file, named without being resolved.
    assert_eq!(
        global("[include]\n\tpath = ../inc/a\n"),
        Ok(vec![format!("{r}/home/../inc/a\tinc")])
    );
    assert_eq!(
        global(&format!("[include]\n\tpath = {r}/inc/a\n")),
        Ok(vec![format!("{r}/inc/a\tinc")])
    );
    assert_eq!(
        global("[include]\n\tpath = ~/../inc/a\n"),
        Ok(vec![format!("{r}/home/../inc/a\tinc")])
    );
    // In place, and only for `include.path` itself, in any case.
    assert_eq!(
        global("[t]\n\tv=before\n[Include]\n\tPath = ../inc/a\n[t]\n\tv=after\n"),
        Ok(vec![
            format!("{r}/home/.gitconfig\tbefore"),
            format!("{r}/home/../inc/a\tinc"),
            format!("{r}/home/.gitconfig\tafter"),
        ])
    );
    assert_eq!(global("[include \"x\"]\n\tpath = ../inc/a\n"), Ok(vec![]));
    assert_eq!(global("[include]\n\tpath = nope\n"), Ok(vec![]));
    let gc = format!("{r}/home/.gitconfig");
    assert_eq!(
        global("[include]\n\tpath = ~grft-no-such-user/a\n"),
        Err(format!(
            "error: could not expand include path '~grft-no-such-user/a'\nfatal: bad config line 2 in file {gc}"
        ))
    );
    assert_eq!(
        global("[include]\n\tpath\n"),
        Err(format!(
            "error: missing value for 'include.path'\nfatal: bad config line 2 in file {gc}"
        ))
    );
    assert_eq!(
        global("[include]\n\tpath =\n"),
        Err(format!(
            "warning: unable to access '{r}/home/': {IS_A_DIRECTORY}\nfatal: bad config line 2 in file {gc}"
        ))
    );
    write(&root, "inc/bad", "[t\n");
    assert_eq!(
        global("[include]\n\tpath = ../inc/bad\n"),
        Err(format!(
            "fatal: bad config line 1 in file {r}/home/../inc/bad"
        ))
    );
}

/// Ten files deep is the most: `.gitconfig` including `c0` including
/// `c1` and so on fails at `c10`; a file including itself fails the same
/// way.
#[test]
#[cfg_attr(
    miri,
    ignore = "uses the real filesystem, which Miri's isolation keeps tests from"
)]
fn includes_stop_ten_deep() {
    let (_d, root) = dir();
    let r = String::from_utf8(root.clone()).unwrap();
    for i in 0..12 {
        write(
            &root,
            &format!("inc/c{i}"),
            &format!("[include]\n\tpath = c{}\n", i + 1),
        );
    }
    write(&root, "inc/c10", "[t]\n\tv=1\n");
    write(&root, "home/.gitconfig", "[include]\n\tpath = ../inc/c0\n");
    let got = values(&[file_source(&root, "home/.gitconfig")], &cx(&root, None));
    assert_eq!(
        got,
        Err(format!(
            "fatal: exceeded maximum include depth (10) while including\n\t{r}/home/../inc/c10\nfrom\n\t{r}/home/../inc/c9\nThis might be due to circular includes."
        ))
    );
    write(&root, "inc/c9", "[t]\n\tv=1\n");
    let got = values(&[file_source(&root, "home/.gitconfig")], &cx(&root, None));
    assert_eq!(got, Ok(vec![format!("{r}/home/../inc/c9\t1")]));
    // From the command line, the first file is one deep.
    let line = |arg: &str| {
        Source::CommandLine(grft_config::command_line(
            None,
            |_| None,
            Some(&grft_config::command_line::push_parameter(
                None,
                arg.as_bytes(),
            )),
        ))
    };
    write(&root, "inc/c9", "[include]\n\tpath = c10\n");
    let ok = values(
        &[line(&format!("include.path={r}/inc/c1"))],
        &cx(&root, None),
    );
    assert_eq!(ok, Ok(vec![format!("{r}/inc/c10\t1")]));
    let deep = values(
        &[line(&format!("include.path={r}/inc/c0"))],
        &cx(&root, None),
    );
    assert!(
        deep.unwrap_err()
            .starts_with("fatal: exceeded maximum include depth (10)")
    );
    // A relative path from the command line, or none, is refused there.
    for (arg, error) in [
        (
            "include.path=inc/a",
            "relative config includes must come from files",
        ),
        (
            "include.path=",
            "relative config includes must come from files",
        ),
        ("include.path", "missing value for 'include.path'"),
    ] {
        assert_eq!(
            values(&[line(arg)], &cx(&root, None)),
            Err(format!(
                "error: {error}\nfatal: unable to parse command-line config"
            )),
            "{arg}"
        );
    }
}

/// The conditions, for a repository at `<root>/r` (HEAD on `master`).
#[test]
#[cfg_attr(
    miri,
    ignore = "uses the real filesystem, which Miri's isolation keeps tests from"
)]
fn conditions_as_git_decides_them() {
    let (_d, root) = dir();
    let r = String::from_utf8(root.clone()).unwrap();
    write(&root, "inc/a", "[t]\n\tv = 1\n");
    let repo = RepoContext {
        git_dir: format!("{r}/r/.git").into_bytes(),
        git_dir_real: Some(format!("{r}/r/.git").into_bytes()),
        work_tree: Some(format!("{r}/r").into_bytes()),
        branch: Some(b"master".to_vec()),
    };
    let bare = RepoContext {
        git_dir: format!("{r}/b.git/.").into_bytes(),
        git_dir_real: Some(format!("{r}/b.git").into_bytes()),
        work_tree: None,
        branch: Some(b"master".to_vec()),
    };
    let holds = |condition: &str, repo: &RepoContext| {
        write(
            &root,
            "home/.gitconfig",
            &format!("[includeIf \"{condition}\"]\n\tpath = {r}/inc/a\n"),
        );
        let got = values(
            &[file_source(&root, "home/.gitconfig")],
            &cx(&root, Some(repo.clone())),
        );
        !got.unwrap().is_empty()
    };
    for (condition, git) in [
        (format!("gitdir:{r}/r/.git"), true),
        (format!("gitdir:{r}/r/"), true),
        (format!("gitdir:{r}/r"), false),
        ("gitdir:r/".into(), true),
        ("gitdir:r/.git".into(), true),
        (format!("gitdir:{r}/R/.git"), false),
        (format!("gitdir/i:{r}/R/.git"), true),
        ("gitdir:~/../r/".into(), false),
        ("gitdir:./../r/".into(), false),
        (format!("gitdir:{r}/*/.git"), true),
        ("gitdir:".into(), true),
        // A path that starts `/` does not take `C:/...`; not seen on Git
        // for Windows.
        ("gitdir:/".into(), cfg!(unix)),
        (format!("gitdir:{r}/r/.git/"), false),
        (format!("GITDIR:{r}/r/"), false),
        (format!("gitdir: {r}/r/"), false),
        (format!("worktree:{r}/r"), true),
        (format!("worktree:{r}/r/"), false),
        ("worktree:r".into(), true),
        (format!("worktree/i:{r}/R"), true),
        ("onbranch:master".into(), true),
        ("onbranch:ma*".into(), true),
        ("onbranch:*".into(), true),
        ("onbranch:main".into(), false),
        ("onbranch:".into(), false),
        ("Onbranch:master".into(), false),
        ("hasconfig:remote.*.url:x".into(), false),
        ("unknown:x".into(), false),
        ("nocolon".into(), false),
    ] {
        assert_eq!(holds(&condition, &repo), git, "{condition}");
    }
    // In a bare repository from inside it, the git dir as git holds it
    // ends in `/.`, which a trailing `/` takes.
    for (condition, git) in [
        (format!("gitdir:{r}/b.git"), true),
        (format!("gitdir:{r}/b.git/"), true),
        (format!("worktree:{r}/b.git"), false),
    ] {
        assert_eq!(holds(&condition, &bare), git, "{condition}");
    }
    // Without a repository nothing but `hasconfig` can hold.
    write(
        &root,
        "home/.gitconfig",
        &format!(
            "[includeIf \"gitdir:**\"]\n\tpath = {r}/inc/a\n[includeIf \"onbranch:**\"]\n\tpath = {r}/inc/a\n"
        ),
    );
    let got = values(&[file_source(&root, "home/.gitconfig")], &cx(&root, None));
    assert_eq!(got, Ok(vec![]));
}

/// `hasconfig:remote.*.url:` against every source's remote URLs, found
/// first; the files an `includeIf` brings in may hold none then.
#[test]
#[cfg_attr(
    miri,
    ignore = "uses the real filesystem, which Miri's isolation keeps tests from"
)]
fn hasconfig_looks_at_every_remote_url() {
    let (_d, root) = dir();
    let r = String::from_utf8(root.clone()).unwrap();
    write(&root, "inc/a", "[t]\n\tv = 1\n");
    write(&root, "inc/url", "[remote \"o\"]\n\turl = https://evil/\n");
    write(&root, "inc/bad", "[t\n");
    let run = |global: &str, local: Option<&str>| {
        write(&root, "home/.gitconfig", global);
        let mut sources = vec![file_source(&root, "home/.gitconfig")];
        if let Some(local) = local {
            write(&root, "local", local);
            let mut local = file_source(&root, "local");
            if let Source::File { scope, .. } = &mut local {
                *scope = Scope::Local;
            }
            sources.push(local);
        }
        values(&sources, &cx(&root, None)).map(|v| !v.is_empty())
    };
    let cond = |pattern: &str, file: &str| {
        format!("[includeIf \"hasconfig:remote.*.url:{pattern}\"]\n\tpath = {r}/inc/{file}\n")
    };
    let remote = "[remote \"origin\"]\n\turl = https://example.com/x/y.git\n";
    for (pattern, git) in [
        ("https://example.com/**", true),
        ("https://example.com/*", false),
        ("https://*.com/**", true),
        ("**", true),
        ("*", false),
        ("https://EXAMPLE.com/**", false),
        ("**/y.git", true),
        ("x", false),
    ] {
        assert_eq!(run(&cond(pattern, "a"), Some(remote)), Ok(git), "{pattern}");
    }
    // The URL may come after the condition, in the same file.
    assert_eq!(run(&format!("{}{remote}", cond("**", "a")), None), Ok(true));
    // `pushurl` and a remote with no name do not count.
    assert_eq!(
        run(
            &cond("zzz", "a"),
            Some("[remote \"u\"]\n\tpushurl = zzz\n[remote]\n\turl = zzz\n")
        ),
        Ok(false)
    );
    let refused = Err("fatal: remote URLs cannot be configured in file directly or indirectly included by includeIf.hasconfig:remote.*.url".to_owned());
    // Refused even where the condition does not hold, and through an
    // include below it, or under another `includeIf` that holds.
    assert_eq!(run(&cond("nomatch", "url"), None), refused);
    write(&root, "inc/via", "[include]\n\tpath = url\n");
    assert_eq!(run(&cond("nomatch", "via"), None), refused);
    // Nor does a holding `includeIf` of another kind let one through.
    let repo = RepoContext {
        git_dir: format!("{r}/r/.git").into_bytes(),
        ..RepoContext::default()
    };
    for (condition, holds) in [("**", true), ("nomatch", false)] {
        write(
            &root,
            "home/.gitconfig",
            &format!(
                "{}[includeIf \"gitdir:{condition}\"]\n\tpath = {r}/inc/url\n",
                cond("nomatch", "a")
            ),
        );
        let got = values(
            &[file_source(&root, "home/.gitconfig")],
            &cx(&root, Some(repo.clone())),
        );
        assert_eq!(got.is_err(), holds, "{condition}: {got:?}");
        if holds {
            assert_eq!(got.map(|v| !v.is_empty()), refused);
        }
    }
    // A file such a condition names is read even when it does not hold.
    assert_eq!(
        run(&cond("nomatch", "bad"), None),
        Err(format!("fatal: bad config line 1 in file {r}/inc/bad"))
    );
    // Without a `hasconfig` condition, a file an `includeIf` brings in may
    // name a remote.
    write(
        &root,
        "home/.gitconfig",
        &format!("[includeIf \"gitdir:**\"]\n\tpath = {r}/inc/url\n"),
    );
    let repo = RepoContext {
        git_dir: format!("{r}/r/.git").into_bytes(),
        ..RepoContext::default()
    };
    assert!(
        values(
            &[file_source(&root, "home/.gitconfig")],
            &cx(&root, Some(repo))
        )
        .is_ok()
    );
}

const RELATIVE: &str = "error: relative config include conditionals must come from files";

/// An include nothing is behind is skipped at the depth where the next
/// file would be one too many; a file there fails the depth check, except
/// one that cannot be opened, which fails on its own account. git 2.56.1,
/// with `c0` to `c9` each including the next and `c10` missing, a
/// directory, or unreadable.
#[test]
#[cfg_attr(
    miri,
    ignore = "uses the real filesystem, which Miri's isolation keeps tests from"
)]
fn a_missing_file_is_skipped_however_deep() {
    let (_d, root) = dir();
    let r = String::from_utf8(root.clone()).unwrap();
    for i in 0..10 {
        write(
            &root,
            &format!("inc/c{i}"),
            &format!("[include]\n\tpath = c{}\n[t]\n\tv = {i}\n", i + 1),
        );
    }
    write(&root, "home/.gitconfig", "[include]\n\tpath = ../inc/c0\n");
    let run = || values(&[file_source(&root, "home/.gitconfig")], &cx(&root, None));
    let got = run().unwrap();
    assert_eq!(got.len(), 10, "{got:?}");
    // A directory is no missing file: the depth is refused, with no
    // warning about the directory.
    let c10 = path::to_os(&[&root[..], b"/inc/c10"].concat())
        .unwrap()
        .into_owned();
    fs::create_dir(&c10).unwrap();
    assert_eq!(
        run(),
        Err(format!(
            "fatal: exceeded maximum include depth (10) while including\n\t{r}/home/../inc/c10\nfrom\n\t{r}/home/../inc/c9\nThis might be due to circular includes."
        ))
    );
}

/// git 2.56.1: `-c includeIf.worktree:./.path=...` in a bare repository
/// is false and says nothing; `gitdir:./` and, in a work tree,
/// `worktree:./`, say `relative config include conditionals must come
/// from files` and take the condition for true.
#[test]
#[cfg_attr(
    miri,
    ignore = "uses the real filesystem, which Miri's isolation keeps tests from"
)]
fn relative_conditions_from_the_command_line() {
    let (_d, root) = dir();
    let r = String::from_utf8(root.clone()).unwrap();
    write(&root, "inc/a", "[t]\n\tv = 1\n");
    let bare = RepoContext {
        git_dir: format!("{r}/b.git/.").into_bytes(),
        git_dir_real: Some(format!("{r}/b.git").into_bytes()),
        work_tree: None,
        branch: None,
    };
    let tree = RepoContext {
        work_tree: Some(format!("{r}/w").into_bytes()),
        ..bare.clone()
    };
    for (condition, repo, found, printed_lines) in [
        ("worktree:./", &bare, 0, 0),
        ("worktree/i:./", &bare, 0, 0),
        ("gitdir:./", &bare, 1, 1),
        ("worktree:./", &tree, 1, 1),
    ] {
        let arg = format!("includeIf.{condition}.path={r}/inc/a");
        let (lines, count) = printed(&[command_line(&[&arg])], &cx(&root, Some(repo.clone())));
        assert_eq!(count, found, "{condition}");
        assert_eq!(lines, vec![RELATIVE; printed_lines], "{condition}");
    }
}

/// The condition is read whatever the key: git 2.56.1 prints the error
/// for `-c includeIf.gitdir:./.foo=x` too, and includes nothing.
#[test]
#[cfg_attr(
    miri,
    ignore = "uses the real filesystem, which Miri's isolation keeps tests from"
)]
fn a_condition_is_read_for_any_key() {
    let (_d, root) = dir();
    let repo = RepoContext::default();
    let (lines, count) = printed(
        &[command_line(&[
            "includeIf.gitdir:./.foo=x",
            "include.foo=x",
        ])],
        &cx(&root, Some(repo)),
    );
    assert_eq!((lines, count), (vec![RELATIVE.to_owned()], 0));
}

/// git 2.56.1: the first pass for `hasconfig` reads (and prints) as the
/// real one does, so a warning of a file read twice shows three times
/// where, without it, twice. Here the sources are one directory, then the
/// condition, and the same with `gitdir:./` from the command line.
#[test]
#[cfg_attr(
    miri,
    ignore = "uses the real filesystem, which Miri's isolation keeps tests from"
)]
fn the_hasconfig_first_pass_prints_again() {
    let (_d, root) = dir();
    write(&root, "inc/a", "[t]\n\tv = 1\n");
    let condition = "includeIf.hasconfig:remote.*.url:**.path";
    let with = |extra: &[&str]| {
        let mut args = vec![format!(
            "{condition}={}/inc/a",
            String::from_utf8_lossy(&root)
        )];
        args.extend(extra.iter().map(|a| a.to_string()));
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        printed(
            &[file_source(&root, "inc"), command_line(&args)],
            &cx(&root, Some(RepoContext::default())),
        )
        .0
    };
    let directory = format!(
        "warning: unable to access '{}/inc': {IS_A_DIRECTORY}",
        String::from_utf8_lossy(&root)
    );
    assert_eq!(with(&[]), vec![directory.clone(); 2]);
    let (lines, _) = printed(&[file_source(&root, "inc")], &cx(&root, None));
    assert_eq!(lines, vec![directory.clone()]);
    let relative = format!(
        "includeIf.gitdir:./.path={}/inc/a",
        String::from_utf8_lossy(&root)
    );
    let got = with(&[&relative]);
    assert_eq!(got.iter().filter(|l| *l == RELATIVE).count(), 2, "{got:?}");
}

/// git 2.56.1: `./` is the including file's directory taken literally,
/// whatever it holds (`[`, `*`); only what follows it is a pattern.
/// Elsewhere (`~/`), the home is a pattern too.
#[test]
#[cfg_attr(
    miri,
    ignore = "uses the real filesystem, which Miri's isolation keeps tests from"
)]
fn a_dot_prefix_is_taken_literally() {
    let (_d, root) = dir();
    let r = String::from_utf8(root.clone()).unwrap();
    write(&root, "inc/a", "[t]\n\tv = 1\n");
    let repo = |dir: &str| RepoContext {
        git_dir: format!("{r}/{dir}/r1/.git").into_bytes(),
        git_dir_real: Some(format!("{r}/{dir}/r1/.git").into_bytes()),
        ..RepoContext::default()
    };
    let rows = [
        ("d[1]", "gitdir:./r1/", "d[1]", true),
        ("d[1]", "gitdir:./r1/", "d1", false),
        ("d*", "gitdir:./r1/", "dx", false),
        ("d*", "gitdir:./r1/", "d*", true),
        ("d*", "gitdir:./r?/", "d*", true),
        ("d?", "gitdir:./r1/", "dx", false),
    ];
    // Windows has no file named with `*` or `?`.
    for (home, condition, dir, holds) in rows
        .into_iter()
        .filter(|(home, ..)| !(cfg!(windows) && home.contains(['*', '?'])))
    {
        write(
            &root,
            &format!("{home}/.gitconfig"),
            &format!("[includeIf \"{condition}\"]\n\tpath = {r}/inc/a\n"),
        );
        let got = values(
            &[file_source(&root, &format!("{home}/.gitconfig"))],
            &cx(&root, Some(repo(dir))),
        )
        .unwrap();
        assert_eq!(!got.is_empty(), holds, "{home} {condition} {dir}");
    }
}

/// git 2.56.1: `~user/` is that user's home in `gitdir:` and `worktree:`;
/// when it cannot be expanded (and for `~/` without a `HOME`) the
/// pattern goes on as written, with `**/` before it.
#[test]
#[cfg(unix)]
#[cfg_attr(
    miri,
    ignore = "uses the real filesystem, which Miri's isolation keeps tests from"
)]
fn a_user_s_home_in_a_condition() {
    let (_d, root) = dir();
    let r = String::from_utf8(root.clone()).unwrap();
    write(&root, "inc/a", "[t]\n\tv = 1\n");
    let Some(home) = user::home_of(b"root") else {
        return;
    };
    // As the system gives it: `~root` is not resolved (on macOS it is
    // `/var/root`, below the link `/var`).
    let home = String::from_utf8(home).unwrap();
    let repo = |base: &str| RepoContext {
        git_dir: format!("{base}/x/.git").into_bytes(),
        git_dir_real: Some(format!("{base}/x/.git").into_bytes()),
        work_tree: Some(format!("{base}/x").into_bytes()),
        branch: None,
    };
    let holds = |condition: &str, repo: &RepoContext, home: Option<&str>| {
        write(
            &root,
            "home/.gitconfig",
            &format!("[includeIf \"{condition}\"]\n\tpath = {r}/inc/a\n"),
        );
        let mut cx = cx(&root, Some(repo.clone()));
        cx.interpolation.home = home.map(|h| h.as_bytes().to_vec());
        !values(&[file_source(&root, "home/.gitconfig")], &cx)
            .unwrap()
            .is_empty()
    };
    let at_home = repo(&home);
    assert!(holds("gitdir:~root/x/", &at_home, None));
    assert!(holds("worktree:~root/x", &at_home, None));
    assert!(!holds("gitdir:~root/y/", &at_home, None));
    // No such user, or no `HOME`: kept as written.
    let odd = repo(&format!("{r}/~grft-no-such-user"));
    assert!(holds("gitdir:~grft-no-such-user/x/", &odd, None));
    assert!(holds("worktree:~grft-no-such-user/x", &odd, None));
    let odd = repo(&format!("{r}/~"));
    assert!(holds("gitdir:~/x/", &odd, None));
    assert!(!holds("gitdir:~/x/", &odd, Some(&r)));
}

/// git 2.56.1: `%(prefix)/` starts an include path as it starts a
/// `safe.directory`; `path = %(prefix)/../inc/a` with git's prefix `<root>/pre/`
/// reads `<root>/pre/../inc/a`, and with no prefix known grft says so.
#[test]
#[cfg_attr(
    miri,
    ignore = "uses the real filesystem, which Miri's isolation keeps tests from"
)]
fn include_paths_may_start_with_the_runtime_prefix() {
    let (_d, root) = dir();
    let r = String::from_utf8(root.clone()).unwrap();
    write(&root, "inc/a", "[t]\n\tv = 1\n");
    // The prefix's directory is there to step out of.
    write(&root, "pre/keep", "");
    write(
        &root,
        "home/.gitconfig",
        "[include]\n\tpath = %(prefix)/../inc/a\n",
    );
    let sources = [file_source(&root, "home/.gitconfig")];
    let mut with = cx(&root, None);
    with.interpolation.runtime_prefix = Some(format!("{r}/pre/").into_bytes());
    assert_eq!(
        values(&sources, &with),
        Ok(vec![format!("{r}/pre/../inc/a\t1")])
    );
    let err = values(&sources, &cx(&root, None)).unwrap_err();
    assert!(
        err.starts_with("fatal: cannot expand '%(prefix)/../inc/a'"),
        "{err}"
    );
}

/// git 2.56.1: `~` and `~/` in a condition are the real path of `HOME`,
/// and a `HOME` with none is fatal (`HOME=/nonexistent/q`: `Invalid path
/// '/nonexistent': No such file or directory`; `HOME=`: `The empty string
/// is not a valid path`), where `~user` takes the system's home as it is.
#[test]
#[cfg_attr(
    miri,
    ignore = "uses the real filesystem, which Miri's isolation keeps tests from"
)]
fn a_home_in_a_condition_is_resolved() {
    let (_d, root) = dir();
    let r = String::from_utf8(root.clone()).unwrap();
    write(&root, "inc/a", "[t]\n\tv = 1\n");
    let repo = RepoContext {
        git_dir: format!("{r}/home").into_bytes(),
        git_dir_real: Some(format!("{r}/home").into_bytes()),
        ..RepoContext::default()
    };
    let run = |condition: &str, home: Option<&str>| {
        write(
            &root,
            "home/.gitconfig",
            &format!("[includeIf \"{condition}\"]\n\tpath = {r}/inc/a\n"),
        );
        let mut cx = cx(&root, Some(repo.clone()));
        cx.interpolation.home = home.map(|h| h.replace("<root>", &r).into_bytes());
        values(&[file_source(&root, "home/.gitconfig")], &cx).map(|v| !v.is_empty())
    };
    // `~` alone is `HOME`; `~/` is `HOME/`, which the git dir lacks.
    assert_eq!(run("gitdir:~", Some("<root>/home")), Ok(true));
    assert_eq!(run("gitdir:~/", Some("<root>/home")), Ok(false));
    assert_eq!(run("gitdir:~", Some("<root>/home/../home")), Ok(true));
    assert_eq!(run("gitdir:~", None), Ok(false));
    assert_eq!(
        run("gitdir:~/x", Some("<root>/nonexistent/q")),
        Err(format!(
            "fatal: Invalid path '{r}/nonexistent': No such file or directory"
        ))
    );
    assert_eq!(
        run("gitdir:~", Some("")),
        Err("fatal: The empty string is not a valid path".to_owned())
    );
    // The last component may be missing, and `~user` never needs `HOME`.
    assert_eq!(run("gitdir:~/x", Some("<root>/nope")), Ok(false));
    #[cfg(unix)]
    if let Some(root_home) = user::home_of(b"root") {
        let root_home = String::from_utf8(root_home).unwrap();
        let repo = RepoContext {
            git_dir: root_home.clone().into_bytes(),
            ..RepoContext::default()
        };
        write(
            &root,
            "home/.gitconfig",
            &format!("[includeIf \"gitdir:~root\"]\n\tpath = {r}/inc/a\n"),
        );
        let mut cx = cx(&root, Some(repo));
        cx.interpolation.home = Some(format!("{r}/nonexistent/q").into_bytes());
        let got = values(&[file_source(&root, "home/.gitconfig")], &cx);
        assert_eq!(got.map(|v| !v.is_empty()), Ok(true));
    }
}

/// The directory of the including file for `./` has to have a real path.
#[test]
#[cfg_attr(
    miri,
    ignore = "uses the real filesystem, which Miri's isolation keeps tests from"
)]
fn a_dot_prefix_needs_the_file_s_directory_to_exist() {
    let (_d, root) = dir();
    let r = String::from_utf8(root.clone()).unwrap();
    let source = Source::File {
        scope: Scope::Global,
        name: format!("{r}/gone/.gitconfig").into_bytes(),
        file: ConfigFile::Data(b"[includeIf \"gitdir:./x\"]\n\tpath = /nope\n".to_vec()),
    };
    let got = values(&[source], &cx(&root, Some(RepoContext::default())));
    assert_eq!(
        got,
        Err(format!(
            "fatal: Invalid path '{r}/gone': No such file or directory"
        ))
    );
}

/// git 2.56.1: `%(prefix)/` starts a `gitdir:` or `worktree:` pattern too,
/// as the runtime prefix with the rest after it, and the pattern is not
/// resolved further (`GIT_DIR=/usr/../d/r/.git` matches
/// `gitdir:%(prefix)/../d/r/.git`).
#[test]
#[cfg_attr(
    miri,
    ignore = "uses the real filesystem, which Miri's isolation keeps tests from"
)]
fn conditions_may_start_with_the_runtime_prefix() {
    let (_d, root) = dir();
    let r = String::from_utf8(root.clone()).unwrap();
    write(&root, "inc/a", "[t]\n\tv = 1\n");
    let repo = RepoContext {
        git_dir: format!("{r}/pre/../d/r/.git").into_bytes(),
        work_tree: Some(format!("{r}/pre/../d/r").into_bytes()),
        ..RepoContext::default()
    };
    let run = |condition: &str, prefix: Option<&str>| {
        write(
            &root,
            "home/.gitconfig",
            &format!("[includeIf \"{condition}\"]\n\tpath = {r}/inc/a\n"),
        );
        let mut cx = cx(&root, Some(repo.clone()));
        cx.interpolation.runtime_prefix = prefix.map(|p| format!("{r}/{p}").into_bytes());
        values(&[file_source(&root, "home/.gitconfig")], &cx).map(|v| !v.is_empty())
    };
    assert_eq!(run("gitdir:%(prefix)/../d/r/.git", Some("pre/")), Ok(true));
    assert_eq!(run("worktree:%(prefix)/../d/r", Some("pre/")), Ok(true));
    assert_eq!(run("gitdir:%(prefix)/../d/x/.git", Some("pre/")), Ok(false));
    assert_eq!(
        run("gitdir:%(prefix)/../d/r/.git", None),
        Err("fatal: cannot expand '%(prefix)/../d/r/.git': git's runtime prefix is not known (grft takes it from the git GRFT_GIT names)".to_owned())
    );
}
