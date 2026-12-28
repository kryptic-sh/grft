//! `git cat-file`: inspect object existence, type, size, or content from the
//! object database (`-e`, `-t`, `-s`, `-p`, or `<type> <object>`).

use std::ffi::OsString;
use std::io::Write;
use std::path::PathBuf;

use grft_core::hash::ObjectId;
use grft_core::object::{
    Commit,
    ObjectType,
    Tag,
    Tree,
};
use grft_core::odb::{
    Odb,
    OdbError,
};
use grft_core::repo::{
    self,
    Environment,
    Repository,
    path,
    vars,
};

use crate::{
    Context,
    FATAL,
    USAGE,
    not_implemented,
};

/// Maximum number of annotated tags peeled in `<type> <object>` mode before
/// treating a tag chain as cyclic or too deep.
const MAX_PEEL_DEPTH: usize = 64;

/// Long options git's `cat-file` accepts that grft does not implement yet.
const NOT_YET_EXACT: &[&[u8]] = &[
    b"--allow-unknown-type",
    b"--no-allow-unknown-type",
    b"--use-mailmap",
    b"--no-use-mailmap",
    b"--mailmap",
    b"--no-mailmap",
    b"--batch",
    b"--batch-check",
    b"--batch-command",
    b"--batch-all-objects",
    b"--buffer",
    b"--no-buffer",
    b"--follow-symlinks",
    b"--no-follow-symlinks",
    b"--unordered",
    b"--no-unordered",
    b"--textconv",
    b"--filters",
    b"--path",
    b"--no-path",
    b"--filter",
    b"--no-filter",
    b"--end-of-options",
    b"--help",
];

/// Prefixes of `cat-file` long options that take `=<value>`, not implemented yet.
const NOT_YET_PREFIXES: &[&[u8]] = &[
    b"--batch=",
    b"--batch-check=",
    b"--batch-command=",
    b"--path=",
    b"--filter=",
];

/// Options answered by this module, for [`crate::command_names`].
pub fn option_names() -> impl Iterator<Item = &'static str> {
    ["-e", "-p", "-t", "-s"].into_iter()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FlagMode {
    Type,
    Size,
    Exists,
    Pretty,
}

impl FlagMode {
    const fn switch(self) -> char {
        match self {
            Self::Type => 't',
            Self::Size => 's',
            Self::Exists => 'e',
            Self::Pretty => 'p',
        }
    }
}

enum Action<'a> {
    Flag(FlagMode, &'a [u8]),
    Typed { kind: &'a [u8], object: &'a [u8] },
}

enum ParseError<'a> {
    NotImplemented(&'a [u8]),
    Exit(u8),
}

/// `git cat-file <args>`.
pub fn run(args: &[OsString], cx: &Context, stdout: &mut dyn Write, stderr: &mut dyn Write) -> u8 {
    if args.len() == 1 && args[0].as_encoded_bytes() == b"-h" {
        return not_implemented(stderr, Some(b"cat-file -h"));
    }

    let found = match crate::setup(cx, true, stderr) {
        Ok(found) => found,
        Err(e) => {
            let _ = stderr.write_all(&repo::report_line("fatal", e.to_string().as_bytes()));
            return FATAL;
        }
    };
    let _ = stderr.write_all(&found.report());
    let Ok(repo) = found.result else {
        return FATAL;
    };

    let action = match parse_args(args, stderr) {
        Ok(action) => action,
        Err(ParseError::NotImplemented(arg)) => {
            let what = [b"cat-file ", arg].concat();
            return not_implemented(stderr, Some(&what));
        }
        Err(ParseError::Exit(code)) => return code,
    };

    let obj_arg = match action {
        Action::Flag(_, object) | Action::Typed { object, .. } => object,
    };
    let Ok(oid) = ObjectId::from_hex(repo.object_format(), obj_arg) else {
        return fatal_bytes(stderr, &[b"Not a valid object name ", obj_arg].concat());
    };

    let expected_type = match action {
        Action::Flag(_, _) => None,
        Action::Typed { kind, .. } => match ObjectType::from_bytes(kind) {
            Ok(parsed) => Some(parsed),
            Err(_) => {
                return fatal_bytes(stderr, &[b"invalid object type \"", kind, b"\""].concat());
            }
        },
    };

    let dir = match objects_dir(&repo, &cx.env) {
        Ok(dir) => dir,
        Err(msg) => return fatal_bytes(stderr, msg.as_bytes()),
    };
    let odb = Odb::open(dir, repo.object_format());

    match action {
        Action::Flag(FlagMode::Exists, _) => match odb.exists(&oid) {
            Ok(true) => 0,
            Ok(false) => 1,
            Err(err) => fatal_bytes(stderr, err.to_string().as_bytes()),
        },
        Action::Flag(mode @ (FlagMode::Type | FlagMode::Size), _) => match odb.read_header(&oid) {
            Ok(header) => {
                match mode {
                    FlagMode::Type => {
                        let _ = writeln!(stdout, "{}", header.kind);
                    }
                    FlagMode::Size => {
                        let _ = writeln!(stdout, "{}", header.size);
                    }
                    FlagMode::Exists | FlagMode::Pretty => {}
                }
                0
            }
            Err(err) => {
                if !matches!(err, OdbError::NotFound(_)) {
                    let _ =
                        stderr.write_all(&repo::report_line("error", err.to_string().as_bytes()));
                }
                fatal_bytes(stderr, b"git cat-file: could not get object info")
            }
        },
        Action::Flag(FlagMode::Pretty, _) => match odb.read_object(&oid) {
            Ok(obj) => {
                if obj.kind == ObjectType::Tree {
                    match Tree::parse(repo.object_format(), &obj.data) {
                        Ok(tree) => {
                            let _ = tree.format_pretty(repo.quote_path(), stdout);
                            0
                        }
                        Err(err) => fatal_bytes(stderr, err.to_string().as_bytes()),
                    }
                } else {
                    let _ = stdout.write_all(&obj.data);
                    0
                }
            }
            Err(err) => {
                if !matches!(err, OdbError::NotFound(_)) {
                    let _ =
                        stderr.write_all(&repo::report_line("error", err.to_string().as_bytes()));
                }
                fatal_bytes(stderr, &[b"Not a valid object name ", obj_arg].concat())
            }
        },
        Action::Typed { .. } => {
            let expected = expected_type.expect("typed action always parses an object type");
            read_peeled(&odb, &repo, oid, obj_arg, expected, stdout, stderr)
        }
    }
}

fn read_peeled(
    odb: &Odb,
    repo: &Repository,
    start: ObjectId,
    obj_arg: &[u8],
    expected: ObjectType,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> u8 {
    let bad_file = || [b"git cat-file ", obj_arg, b": bad file"].concat();
    let mut current = start;
    let mut tag_depth = 0usize;

    loop {
        let obj = match odb.read_object(&current) {
            Ok(obj) => obj,
            Err(OdbError::NotFound(_)) => return fatal_bytes(stderr, &bad_file()),
            Err(err) => {
                let _ = stderr.write_all(&repo::report_line("error", err.to_string().as_bytes()));
                return fatal_bytes(stderr, &bad_file());
            }
        };

        if obj.kind == expected {
            let _ = stdout.write_all(&obj.data);
            return 0;
        }

        if obj.kind == ObjectType::Tag {
            tag_depth += 1;
            if tag_depth > MAX_PEEL_DEPTH {
                return fatal_bytes(stderr, &bad_file());
            }
            let Ok(tag) = Tag::parse(repo.object_format(), &obj.data) else {
                return fatal_bytes(stderr, &bad_file());
            };
            current = tag.object;
            continue;
        }

        if obj.kind == ObjectType::Commit && expected == ObjectType::Tree {
            let Ok(commit) = Commit::parse(repo.object_format(), &obj.data) else {
                return fatal_bytes(stderr, &bad_file());
            };
            current = commit.tree;
            continue;
        }

        return fatal_bytes(stderr, &bad_file());
    }
}

fn parse_args<'a>(
    args: &'a [OsString],
    stderr: &mut dyn Write,
) -> Result<Action<'a>, ParseError<'a>> {
    let mut flag: Option<FlagMode> = None;
    let mut positional: Vec<&'a [u8]> = Vec::new();
    let mut after_double_dash = false;

    for raw in args {
        let arg = raw.as_encoded_bytes();
        if after_double_dash {
            positional.push(arg);
            continue;
        }
        if arg == b"--" {
            after_double_dash = true;
            continue;
        }
        if arg == b"-" || !arg.starts_with(b"-") {
            positional.push(arg);
            continue;
        }
        if let Some(name) = arg.strip_prefix(b"--") {
            if is_unimplemented_long(arg) {
                return Err(ParseError::NotImplemented(arg));
            }
            let _ = stderr.write_all(b"error: unknown option `");
            let _ = stderr.write_all(name);
            let _ = stderr.write_all(b"'\n");
            write_usage(stderr, false);
            return Err(ParseError::Exit(USAGE));
        }
        for &ch in &arg[1..] {
            let next = match ch {
                b't' => FlagMode::Type,
                b's' => FlagMode::Size,
                b'e' => FlagMode::Exists,
                b'p' => FlagMode::Pretty,
                b'z' | b'Z' | b'h' => return Err(ParseError::NotImplemented(arg)),
                other => {
                    let _ = stderr.write_all(b"error: unknown switch `");
                    let _ = stderr.write_all(&[other]);
                    let _ = stderr.write_all(b"'\n");
                    write_usage(stderr, false);
                    return Err(ParseError::Exit(USAGE));
                }
            };
            if let Some(prev) = flag
                && prev != next
            {
                let _ = writeln!(
                    stderr,
                    "error: options '-{}' and '-{}' cannot be used together",
                    next.switch(),
                    prev.switch()
                );
                return Err(ParseError::Exit(USAGE));
            }
            flag = Some(next);
        }
    }

    if let Some(mode) = flag {
        match positional.as_slice() {
            [] => {
                let _ = writeln!(
                    stderr,
                    "fatal: <object> required with '-{}'\n",
                    mode.switch()
                );
                write_usage(stderr, true);
                Err(ParseError::Exit(USAGE))
            }
            [object] => Ok(Action::Flag(mode, object)),
            _ => {
                let _ = writeln!(stderr, "fatal: too many arguments\n");
                write_usage(stderr, true);
                Err(ParseError::Exit(USAGE))
            }
        }
    } else {
        match positional.as_slice() {
            [] => {
                write_usage(stderr, true);
                Err(ParseError::Exit(USAGE))
            }
            [kind, object] => Ok(Action::Typed { kind, object }),
            other => {
                let _ = writeln!(
                    stderr,
                    "fatal: only two arguments allowed in <type> <object> mode, not {}\n",
                    other.len()
                );
                write_usage(stderr, true);
                Err(ParseError::Exit(USAGE))
            }
        }
    }
}

fn is_unimplemented_long(arg: &[u8]) -> bool {
    NOT_YET_EXACT.contains(&arg) || NOT_YET_PREFIXES.iter().any(|p| arg.starts_with(p))
}

fn objects_dir(repo: &Repository, env: &Environment) -> Result<PathBuf, String> {
    let dir = match env.var(vars::GIT_OBJECT_DIRECTORY) {
        Some(val) if !val.is_empty() => path::from_arg(val),
        _ => {
            let mut out = repo.common_dir().to_vec();
            if !out.last().is_some_and(|&b| path::is_dir_sep(b)) {
                out.push(b'/');
            }
            out.extend_from_slice(b"objects");
            out
        }
    };
    let joined = path::join(repo.cwd(), &dir);
    path::to_os(&joined)
        .map(std::borrow::Cow::into_owned)
        .map_err(|e| {
            format!(
                "Invalid path '{}': {}",
                String::from_utf8_lossy(&joined),
                path::os_error_message(&e)
            )
        })
}

fn fatal_bytes(stderr: &mut dyn Write, message: &[u8]) -> u8 {
    let _ = stderr.write_all(&repo::report_line("fatal", message));
    FATAL
}

fn write_usage(stderr: &mut dyn Write, post_parse: bool) {
    let mailmap_ellipsis = if post_parse { "... " } else { "    " };
    let _ = write!(
        stderr,
        "\
usage: git cat-file <type> <object>
   or: git cat-file (-e | -p | -t | -s) <object>
   or: git cat-file (--textconv | --filters)
                    [<rev>:<path|tree-ish> | --path=<path|tree-ish> <rev>]
   or: git cat-file (--batch | --batch-check | --batch-command) [--batch-all-objects]
                    [--buffer] [--follow-symlinks] [--unordered]
                    [--textconv | --filters] [-Z]

Check object existence or emit object contents
    -e                    check if <object> exists
    -p                    pretty-print <object> content

Emit [broken] object attributes
    -t                    show object type (one of 'blob', 'tree', 'commit', 'tag', ...)
    -s                    show object size
    --[no-]use-mailmap    use mail map file
    --[no-]mailmap {mailmap_ellipsis}   alias of --use-mailmap

Batch objects requested on stdin (or --batch-all-objects)
    --batch[=<format>]    show full <object> or <rev> contents
    --batch-check[=<format>]
                          like --batch, but don't emit <contents>
    -Z                    stdin and stdout is NUL-terminated
    --batch-command[=<format>]
                          read commands from stdin
    --batch-all-objects   with --batch[-check]: ignores stdin, batches all known objects

Change or optimize batch output
    --[no-]buffer         buffer --batch output
    --[no-]follow-symlinks
                          follow in-tree symlinks
    --[no-]unordered      do not order objects before emitting them

Emit object (blob or tree) with conversion or filter (stand-alone, or with batch)
    --textconv            run textconv on object's content
    --filters             run filters on object's content
    --[no-]path blob|tree use a <path> for (--textconv | --filters); Not with 'batch'
    --[no-]filter <args>  object filtering

"
    );
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{
        Path,
        PathBuf,
    };
    use std::sync::atomic::{
        AtomicU64,
        Ordering,
    };

    use grft_core::hash::ObjectFormat;

    use super::*;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            static COUNTER: AtomicU64 = AtomicU64::new(0);
            let id = COUNTER.fetch_add(1, Ordering::Relaxed);
            let path =
                std::env::temp_dir().join(format!("grft-cmd-test-{}-{id}", std::process::id()));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn zlib_stored(raw: &[u8]) -> Vec<u8> {
        let len = u16::try_from(raw.len()).unwrap();
        let nlen = !len;
        let mut out = vec![0x78, 0x01, 0x01];
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&nlen.to_le_bytes());
        out.extend_from_slice(raw);

        let mut s1: u32 = 1;
        let mut s2: u32 = 0;
        for &b in raw {
            s1 = (s1 + u32::from(b)) % 65521;
            s2 = (s2 + s1) % 65521;
        }
        let adler = (s2 << 16) | s1;
        out.extend_from_slice(&adler.to_be_bytes());
        out
    }

    fn args(list: &[&str]) -> Vec<OsString> {
        list.iter().map(OsString::from).collect()
    }

    fn write_loose_object(objects_dir: &Path, oid: &ObjectId, kind: ObjectType, data: &[u8]) {
        let mut raw = format!("{} {}\0", kind, data.len()).into_bytes();
        raw.extend_from_slice(data);
        let compressed = zlib_stored(&raw);

        let hex = oid.to_string();
        let (fanout, rest) = hex.split_at(2);
        let path = objects_dir.join(fanout).join(rest);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, compressed).unwrap();
    }

    fn init_repo(dir: &Path) {
        let git_dir = dir.join(".git");
        fs::create_dir_all(git_dir.join("objects")).unwrap();
        fs::create_dir_all(git_dir.join("refs/heads")).unwrap();
        fs::write(git_dir.join("HEAD"), b"ref: refs/heads/main\n").unwrap();
        fs::write(
            git_dir.join("config"),
            b"[core]\n\trepositoryformatversion = 0\n\tfilemode = true\n\tbare = false\n",
        )
        .unwrap();
    }

    fn run_cat_file(dir: &Path, cli_args: &[&str]) -> (u8, Vec<u8>, Vec<u8>) {
        let env = Environment::new(
            [
                ("GIT_CONFIG_NOSYSTEM", "1"),
                ("GIT_CONFIG_GLOBAL", ""),
                (
                    "GIT_CEILING_DIRECTORIES",
                    dir.parent().unwrap().to_str().unwrap(),
                ),
            ]
            .map(|(k, v)| (k.into(), v.into())),
            Ok(dir.to_path_buf()),
        );
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let mut argv = vec![OsString::from("grft"), OsString::from("cat-file")];
        argv.extend(cli_args.iter().map(OsString::from));
        let code = crate::run(argv, &env, &mut out, &mut err);
        (code, out, err)
    }

    #[test]
    fn parses_flags_and_positional_modes() {
        let mut err = Vec::new();
        let a = args(&["-t", "0123456789abcdef0123456789abcdef01234567"]);
        assert!(matches!(
            parse_args(&a, &mut err),
            Ok(Action::Flag(
                FlagMode::Type,
                b"0123456789abcdef0123456789abcdef01234567"
            ))
        ));

        let a = args(&["-p", "--", "-t"]);
        assert!(matches!(
            parse_args(&a, &mut err),
            Ok(Action::Flag(FlagMode::Pretty, b"-t"))
        ));

        let a = args(&["tree", "0123456789abcdef0123456789abcdef01234567"]);
        assert!(matches!(
            parse_args(&a, &mut err),
            Ok(Action::Typed {
                kind: b"tree",
                object: b"0123456789abcdef0123456789abcdef01234567"
            })
        ));
    }

    #[test]
    fn detects_unimplemented_options() {
        for flag in [
            "--batch",
            "--batch=%(objectname)",
            "--batch-check",
            "--batch-all-objects",
            "--textconv",
            "--filters",
            "--allow-unknown-type",
            "--follow-symlinks",
            "--buffer",
            "-z",
            "-Z",
            "--mailmap",
            "--use-mailmap",
        ] {
            let mut err = Vec::new();
            let a = args(&[flag]);
            assert!(
                matches!(parse_args(&a, &mut err), Err(ParseError::NotImplemented(_))),
                "{flag}"
            );
        }
    }

    #[test]
    fn corrupt_loose_object_maps_cleanly_without_panicking() {
        let tmp = TempDir::new();
        let repo_dir = tmp.path().join("repo");
        init_repo(&repo_dir);

        let hex = "ce013625030ba8dba906f756967f9e9ca394464a";
        let loose = repo_dir.join(".git/objects/ce/013625030ba8dba906f756967f9e9ca394464a");
        fs::create_dir_all(loose.parent().unwrap()).unwrap();
        fs::write(&loose, b"not zlib").unwrap();

        let (code, out, err) = run_cat_file(&repo_dir, &["-e", hex]);
        assert_eq!((code, out, err), (0, Vec::new(), Vec::new()));

        for flag in ["-t", "-s"] {
            let (code, out, err) = run_cat_file(&repo_dir, &[flag, hex]);
            assert_eq!(code, 128);
            assert!(out.is_empty());
            assert!(err.ends_with(b"fatal: git cat-file: could not get object info\n"));
        }

        let (code, out, err) = run_cat_file(&repo_dir, &["-p", hex]);
        assert_eq!(code, 128);
        assert!(out.is_empty());
        assert!(err.ends_with(format!("fatal: Not a valid object name {hex}\n").as_bytes()));

        let (code, out, err) = run_cat_file(&repo_dir, &["blob", hex]);
        assert_eq!(code, 128);
        assert!(out.is_empty());
        assert!(err.ends_with(format!("fatal: git cat-file {hex}: bad file\n").as_bytes()));
    }

    #[test]
    fn deep_tag_chain_stops_at_max_peel_depth() {
        let tmp = TempDir::new();
        let repo_dir = tmp.path().join("repo");
        init_repo(&repo_dir);
        let objects_dir = repo_dir.join(".git/objects");

        let blob_data = b"hello\n";
        let mut current =
            grft_core::object::hash_object(ObjectFormat::Sha1, ObjectType::Blob, blob_data)
                .unwrap();
        write_loose_object(&objects_dir, &current, ObjectType::Blob, blob_data);

        let mut target_type = ObjectType::Blob;
        for depth in 0..=MAX_PEEL_DEPTH {
            let payload = format!(
                "object {current}\ntype {target_type}\ntag t{depth}\ntagger A <a@b> 0 +0000\n\nm\n"
            );
            current = grft_core::object::hash_object(
                ObjectFormat::Sha1,
                ObjectType::Tag,
                payload.as_bytes(),
            )
            .unwrap();
            write_loose_object(&objects_dir, &current, ObjectType::Tag, payload.as_bytes());
            target_type = ObjectType::Tag;
        }

        let hex = current.to_string();
        let (code, out, err) = run_cat_file(&repo_dir, &["blob", &hex]);
        assert_eq!(code, 128);
        assert!(out.is_empty());
        assert_eq!(
            String::from_utf8(err).unwrap(),
            format!("fatal: git cat-file {hex}: bad file\n")
        );
    }

    #[cfg(unix)]
    #[test]
    fn non_utf8_unknown_option_and_switch_preserve_raw_bytes() {
        use std::os::unix::ffi::OsStringExt;

        let mut err = Vec::new();
        let opt = [OsString::from_vec(b"--\xffbad".to_vec())];
        assert!(matches!(
            parse_args(&opt, &mut err),
            Err(ParseError::Exit(USAGE))
        ));
        assert!(err.starts_with(b"error: unknown option `\xffbad'\nusage: git cat-file "));

        let mut err = Vec::new();
        let sw = [OsString::from_vec(b"-\xfe".to_vec())];
        assert!(matches!(
            parse_args(&sw, &mut err),
            Err(ParseError::Exit(USAGE))
        ));
        assert!(err.starts_with(b"error: unknown switch `\xfe'\nusage: git cat-file "));
    }
}
