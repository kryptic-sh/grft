//! Includes against git 2.56.1. Each outcome is what `git config
//! --show-origin --get-all t.v` (or, for an error, any command) gave with
//! the same files in `~/.gitconfig` and around it.

use std::fs;

use super::*;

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
        home: Some([root, b"/home"].concat()),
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
            "warning: unable to access '{r}/home/': Is a directory\nfatal: bad config line 2 in file {gc}"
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
        ("gitdir:/".into(), true),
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
