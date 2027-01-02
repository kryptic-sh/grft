//! git's commands as a library: [`run`] takes argv, an [`Environment`] and
//! the two output streams, does what git does with them, and returns the exit
//! code. The `grft` binary only collects those from the process and calls it;
//! another program can run a command the same way, without spawning anything.
//!
//! Implemented: `--version` (and `version`), `--exec-path`, the global
//! options that choose the repository (`-C`, `--git-dir`, `--work-tree`,
//! `--bare`), `-c <name>=<value>`, `cat-file` (`-t`, `-s`, `-e`, `-p`, `<type>`),
//! `config` (`--get`, `--get-all`, `--list`), `count-objects` (`-v`, `-H`),
//! `describe`, `for-each-ref`, `hash-object` (which reads the process's
//! standard input for `--stdin` and `--stdin-paths`), `log`, `ls-tree`,
//! `merge-base`, `name-rev`, `rev-list`, `rev-parse` (repository questions and full `gitrevisions`
//! resolution), `show`, `show-ref`, `symbolic-ref` (reading), and
//! `verify-pack` (`-v`, `-s`, `--object-format`).
//! Anything else exits 1 with an error saying it is not implemented. Before
//! any of it, as git does, the system and global config files are read
//! ([`grft_core::repo::config`]).

mod cat_file;
mod config;
mod count_objects;
mod describe;
mod for_each_ref;
mod hash_object;
mod log;
mod ls_tree;
mod merge_base;
mod name_rev;
mod pretty;
mod ref_format;
mod rev_diag;
mod rev_list;
mod rev_parse;
mod show;
mod show_ref;
mod symbolic_ref;
mod verify_pack;
mod walk_cli;

use std::ffi::{
    OsStr,
    OsString,
};
use std::fs;
use std::io::Write;
use std::path::Path;

use grft_core::config::command_line::{
    GIT_CONFIG_PARAMETERS,
    push_parameter,
};
pub use grft_core::environment::Environment;
use grft_core::hash::{
    ObjectFormat,
    ObjectId,
};
use grft_core::object::{
    ObjectType,
    Tag,
};
use grft_core::odb::{
    Odb,
    OdbError,
};
use grft_core::refs::{
    RefBackend,
    RefStore,
};
use grft_core::repo::config::Locations;
use grft_core::repo::{
    self,
    DiscoverError,
    Discovery,
    Options,
    RefStorage,
    Repository,
    path,
    report_line,
    vars,
};

/// git's exit code for a fatal error.
const FATAL: u8 = 128;

/// git's exit code for a usage error.
const USAGE: u8 = 129;

/// What git prints after a usage error in its global options.
const GIT_USAGE: &str = "\
usage: git [-v | --version] [-h | --help] [-C <path>] [-c <name>=<value>]
           [--exec-path[=<path>]] [--html-path] [--man-path] [--info-path]
           [-p | --paginate | -P | --no-pager] [--no-replace-objects] [--no-lazy-fetch]
           [--no-optional-locks] [--no-advice] [--bare] [--git-dir=<path>]
           [--work-tree=<path>] [--namespace=<name>] [--config-env=<name>=<envvar>]
           <command> [<args>]
";

/// A global option [`run`] takes before the command.
#[derive(Clone, Copy)]
enum GlobalOption {
    ChangeDir,
    Config,
    GitDir,
    WorkTree,
    Bare,
    ExecPath,
}

/// The global options [`run`] implements, by name. Some also take their
/// value after `=`, which `run` reads apart from this table.
const GLOBAL_OPTIONS: &[(&str, GlobalOption)] = &[
    ("-C", GlobalOption::ChangeDir),
    ("-c", GlobalOption::Config),
    ("--git-dir", GlobalOption::GitDir),
    ("--work-tree", GlobalOption::WorkTree),
    ("--bare", GlobalOption::Bare),
    ("--exec-path", GlobalOption::ExecPath),
];

/// What runs once the global options are read.
#[derive(Clone, Copy)]
enum Builtin {
    Version,
    CatFile,
    Config,
    CountObjects,
    Describe,
    ForEachRef,
    HashObject,
    Log,
    LsTree,
    MergeBase,
    NameRev,
    RevList,
    RevParse,
    Show,
    ShowRef,
    SymbolicRef,
    VerifyPack,
}

/// The commands [`run`] implements, by name. git runs `--version` and `-v`
/// as its `version` command.
const COMMANDS: &[(&str, Builtin)] = &[
    ("version", Builtin::Version),
    ("--version", Builtin::Version),
    ("-v", Builtin::Version),
    ("cat-file", Builtin::CatFile),
    ("config", Builtin::Config),
    ("count-objects", Builtin::CountObjects),
    ("describe", Builtin::Describe),
    ("for-each-ref", Builtin::ForEachRef),
    ("hash-object", Builtin::HashObject),
    ("log", Builtin::Log),
    ("ls-tree", Builtin::LsTree),
    ("merge-base", Builtin::MergeBase),
    ("name-rev", Builtin::NameRev),
    ("rev-list", Builtin::RevList),
    ("rev-parse", Builtin::RevParse),
    ("show", Builtin::Show),
    ("show-ref", Builtin::ShowRef),
    ("symbolic-ref", Builtin::SymbolicRef),
    ("verify-pack", Builtin::VerifyPack),
];

/// What `name` stands for in a table of names.
fn named<T: Copy>(table: &[(&str, T)], name: &[u8]) -> Option<T> {
    table
        .iter()
        .find(|(entry, _)| entry.as_bytes() == name)
        .map(|&(_, value)| value)
}

/// The global options [`run`] takes, from its tables. The `grft` binary's
/// man pages and completions are checked against these.
#[doc(hidden)]
pub fn global_option_names() -> impl Iterator<Item = &'static str> {
    let flags = COMMANDS.iter().map(|&(name, _)| name);
    GLOBAL_OPTIONS
        .iter()
        .map(|&(name, _)| name)
        .chain(flags.filter(|name| name.starts_with('-')))
}

/// The commands [`run`] takes and the options each answers, likewise.
#[doc(hidden)]
pub fn command_names() -> impl Iterator<Item = (&'static str, Vec<&'static str>)> {
    COMMANDS
        .iter()
        .filter(|(name, _)| !name.starts_with('-'))
        .map(|&(name, command)| {
            let options = match command {
                Builtin::Version => Vec::new(),
                Builtin::CatFile => cat_file::option_names().collect(),
                Builtin::Config => config::option_names().collect(),
                Builtin::CountObjects => count_objects::option_names().collect(),
                Builtin::Describe => describe::option_names().collect(),
                Builtin::ForEachRef => for_each_ref::option_names().collect(),
                Builtin::HashObject => hash_object::option_names().collect(),
                Builtin::Log => log::option_names().collect(),
                Builtin::LsTree => ls_tree::option_names().collect(),
                Builtin::MergeBase => merge_base::option_names().collect(),
                Builtin::NameRev => name_rev::option_names().collect(),
                Builtin::RevList => rev_list::option_names().collect(),
                Builtin::RevParse => rev_parse::option_names().collect(),
                Builtin::Show => show::option_names().collect(),
                Builtin::ShowRef => show_ref::option_names().collect(),
                Builtin::SymbolicRef => symbolic_ref::option_names().collect(),
                Builtin::VerifyPack => verify_pack::option_names().collect(),
            };
            (name, options)
        })
}

/// What a command needs from the global options before it: the
/// environment they leave (variables set, directory changed), and
/// `--bare`, which is not a variable.
pub(crate) struct Context {
    pub env: Environment,
    pub force_bare: bool,
    /// The installed git's system config file, asked for once.
    pub system_config: Option<Vec<u8>>,
}

/// Run the command `args` names, as git would, and return its exit code.
///
/// `args` is the whole argv, the program name first. Output goes to
/// `stdout` and `stderr`; as in git, a write that fails changes neither the
/// output that follows nor the exit code.
pub fn run(
    args: impl IntoIterator<Item = OsString>,
    env: &Environment,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> u8 {
    // The program name chooses nothing yet: run as `grft` or as `git`, it
    // behaves the same.
    let args: Vec<OsString> = args.into_iter().skip(1).collect();
    let system_config = match read_early_config(env, stderr) {
        Ok(file) => file,
        Err(code) => return code,
    };
    let mut cx = Context {
        env: env.clone(),
        force_bare: false,
        system_config,
    };
    let mut i = 0;
    while let Some(arg) = args.get(i) {
        let arg = arg.as_encoded_bytes();
        if !arg.starts_with(b"-")
            || matches!(arg, b"--help" | b"-h")
            || named(COMMANDS, arg).is_some()
        {
            break;
        }
        // The value of an option given as a separate argument.
        let mut value = |name: &str| match args.get(i + 1) {
            Some(value) => {
                i += 1;
                Ok(value.clone())
            }
            None => {
                let _ = write!(
                    stderr,
                    "no directory given for '{name}' option\n{GIT_USAGE}"
                );
                Err(USAGE)
            }
        };
        let step = match named(GLOBAL_OPTIONS, arg) {
            Some(GlobalOption::GitDir) => {
                value("--git-dir").map(|v| cx.env.set_var(vars::GIT_DIR, v))
            }
            Some(GlobalOption::WorkTree) => {
                value("--work-tree").map(|v| cx.env.set_var(vars::GIT_WORK_TREE, v))
            }
            Some(GlobalOption::ChangeDir) => {
                value("-C").and_then(|dir| change_dir(&mut cx.env, &dir, stderr))
            }
            Some(GlobalOption::Bare) => bare(&mut cx, stderr),
            Some(GlobalOption::ExecPath) => return exec_path(&cx.env, stdout, stderr),
            Some(GlobalOption::Config) => match args.get(i + 1) {
                Some(arg) => {
                    i += 1;
                    let parameters = cx
                        .env
                        .var(GIT_CONFIG_PARAMETERS)
                        .map(OsStr::as_encoded_bytes);
                    let value = push_parameter(parameters, arg.as_encoded_bytes());
                    cx.env.set_var(GIT_CONFIG_PARAMETERS, os(&value));
                    Ok(())
                }
                None => {
                    let _ = write!(stderr, "-c expects a configuration string\n{GIT_USAGE}");
                    Err(USAGE)
                }
            },
            None => {
                if let Some(dir) = arg.strip_prefix(b"--git-dir=") {
                    cx.env.set_var(vars::GIT_DIR, os(dir));
                } else if let Some(dir) = arg.strip_prefix(b"--work-tree=") {
                    cx.env.set_var(vars::GIT_WORK_TREE, os(dir));
                } else if let Some(rest) = arg.strip_prefix(b"--exec-path") {
                    // git reads any `--exec-path` not followed by `=` as the
                    // query, so `--exec-pathfoo` prints the exec path too.
                    // `--exec-path=<dir>` sets it for a command, which grft
                    // does not run yet.
                    if rest.starts_with(b"=") {
                        return not_implemented(stderr, Some(arg));
                    }
                    return exec_path(&cx.env, stdout, stderr);
                } else if is_known_global_option(arg) {
                    return not_implemented(stderr, Some(arg));
                } else {
                    let _ = write!(
                        stderr,
                        "unknown option: {}\n{GIT_USAGE}",
                        String::from_utf8_lossy(arg)
                    );
                    return USAGE;
                }
                Ok(())
            }
        };
        if let Err(code) = step {
            return code;
        }
        i += 1;
    }
    let command = args
        .get(i)
        .and_then(|a| named(COMMANDS, a.as_encoded_bytes()));
    match command {
        Some(Builtin::Version) => {
            // git exits 0 without a word when stdout cannot take the line
            // (a full disk, a closed pipe), so the write's result decides
            // nothing.
            let _ = writeln!(stdout, "{}", grft_core::version_line());
            0
        }
        Some(Builtin::CatFile) => cat_file::run(&args[i + 1..], &cx, stdout, stderr),
        Some(Builtin::Config) => config::run(&args[i + 1..], &cx, stdout, stderr),
        Some(Builtin::CountObjects) => count_objects::run(&args[i + 1..], &cx, stdout, stderr),
        Some(Builtin::Describe) => describe::run(&args[i + 1..], &cx, stdout, stderr),
        Some(Builtin::ForEachRef) => for_each_ref::run(&args[i + 1..], &cx, stdout, stderr),
        Some(Builtin::HashObject) => hash_object::run(&args[i + 1..], &cx, stdout, stderr),
        Some(Builtin::Log) => log::run(&args[i + 1..], &cx, stdout, stderr),
        Some(Builtin::LsTree) => ls_tree::run(&args[i + 1..], &cx, stdout, stderr),
        Some(Builtin::MergeBase) => merge_base::run(&args[i + 1..], &cx, stdout, stderr),
        Some(Builtin::NameRev) => name_rev::run(&args[i + 1..], &cx, stdout, stderr),
        Some(Builtin::RevList) => rev_list::run(&args[i + 1..], &cx, stdout, stderr),
        Some(Builtin::RevParse) => rev_parse::run(&args[i + 1..], &cx, stdout, stderr),
        Some(Builtin::Show) => show::run(&args[i + 1..], &cx, stdout, stderr),
        Some(Builtin::ShowRef) => show_ref::run(&args[i + 1..], &cx, stdout, stderr),
        Some(Builtin::SymbolicRef) => symbolic_ref::run(&args[i + 1..], &cx, stdout, stderr),
        Some(Builtin::VerifyPack) => verify_pack::run(&args[i + 1..], &cx, stdout, stderr),
        None => not_implemented(stderr, args.get(i).map(|a| a.as_encoded_bytes())),
    }
}

/// The value after an option's `=`, as an OS string: exactly its bytes on
/// Unix. On Windows a value that is not Unicode loses its unpaired
/// surrogates, which no path git can use has.
fn os(value: &[u8]) -> OsString {
    path::to_os(value).map_or_else(
        |_| String::from_utf8_lossy(value).into_owned().into(),
        |p| p.as_os_str().to_owned(),
    )
}

/// The global options git 2.56.1 knows besides those grft handles: any of
/// these is "not implemented"; anything else is git's unknown option.
fn is_known_global_option(arg: &[u8]) -> bool {
    const EXACT: &[&[u8]] = &[
        b"--html-path",
        b"--man-path",
        b"--info-path",
        b"-p",
        b"--paginate",
        b"-P",
        b"--no-pager",
        b"--no-lazy-fetch",
        b"--no-replace-objects",
        b"--namespace",
        b"--config-env",
        b"--literal-pathspecs",
        b"--no-literal-pathspecs",
        b"--glob-pathspecs",
        b"--noglob-pathspecs",
        b"--icase-pathspecs",
        b"--no-optional-locks",
        b"--shallow-file",
        b"--attr-source",
        b"--no-advice",
    ];
    const PREFIXES: &[&[u8]] = &[
        b"--namespace=",
        b"--config-env=",
        b"--list-cmds=",
        b"--attr-source=",
    ];
    EXACT.contains(&arg) || PREFIXES.iter().any(|p| arg.starts_with(p))
}

/// What git does before it reads its options: find the system and global
/// config files and read them from where the command started, dying on a
/// bad one. The system file the installed git uses (with no `GRFT_GIT`,
/// [`config::PLATFORM_SYSTEM_CONFIG`]), for setup to read again; an exit
/// code when git would stop.
fn read_early_config(env: &Environment, stderr: &mut dyn Write) -> Result<Option<Vec<u8>>, u8> {
    let fatal = |stderr: &mut dyn Write, message: String| {
        let _ = stderr.write_all(&report_line("fatal", message.as_bytes()));
        FATAL
    };
    let system = if Locations::needs_default_system(env) {
        grft_core::install::system_config(env, stderr)
            .map_err(|e| {
                if e.already_reported() {
                    FATAL
                } else {
                    fatal(stderr, e.to_string())
                }
            })?
            .or_else(|| repo::config::PLATFORM_SYSTEM_CONFIG.map(<[u8]>::to_vec))
    } else {
        None
    };
    let locations =
        Locations::from_env(env, system.as_deref()).map_err(|e| fatal(stderr, e.to_string()))?;
    let (mut warnings, mut result) = repo::config::read_early(env, &locations, None);
    // An include path starting `%(prefix)/` needs the installed git's
    // prefix: ask for it and read again.
    if matches!(result, Err(DiscoverError::NoRuntimePrefix(_))) {
        let prefix = grft_core::install::runtime_prefix(env, stderr)
            .map_err(|e| fatal(stderr, e.to_string()))?;
        (warnings, result) = repo::config::read_early(env, &locations, Some(&prefix));
    }
    let _ = stderr.write_all(&repo::report(&warnings, result.as_ref().err()));
    result.map(|()| system).map_err(|_| FATAL)
}

/// `git --exec-path`.
fn exec_path(env: &Environment, stdout: &mut dyn Write, stderr: &mut dyn Write) -> u8 {
    match grft_core::exec_path::exec_path_in(env, stderr) {
        Ok(mut dir) => {
            dir.push(b'\n');
            // As for `--version`, a line stdout cannot take is no error.
            let _ = stdout.write_all(&dir);
            0
        }
        Err(e) => {
            let _ = stderr.write_all(&report_line("fatal", e.to_string().as_bytes()));
            FATAL
        }
    }
}

/// `-C <dir>`: move to `dir`, relative to where the options so far moved.
/// An empty `dir` stays put, as in git.
fn change_dir(env: &mut Environment, dir: &OsStr, stderr: &mut dyn Write) -> Result<(), u8> {
    if dir.is_empty() {
        return Ok(());
    }
    // Never against the process's own directory: with no working
    // directory to start from, only an absolute path can be entered, and a
    // relative one fails as git's `chdir` does from a directory that is
    // gone.
    let target = match env.cwd() {
        Ok(cwd) => Ok(cwd.join(dir)),
        Err(_) if Path::new(dir).is_absolute() => Ok(Path::new(dir).to_owned()),
        Err(_) => Err(std::io::Error::from(std::io::ErrorKind::NotFound)),
    };
    let entered = target.and_then(fs::canonicalize).and_then(|real| {
        if real.is_dir() {
            Ok(real)
        } else {
            Err(std::io::ErrorKind::NotADirectory.into())
        }
    });
    match entered {
        Ok(real) => {
            env.set_cwd(git_form(&real));
            Ok(())
        }
        Err(e) => {
            let message = [
                b"cannot change to '",
                dir.as_encoded_bytes(),
                b"': ",
                path::os_error_message(&e).as_bytes(),
            ]
            .concat();
            let _ = stderr.write_all(&report_line("fatal", &message));
            Err(FATAL)
        }
    }
}

/// `--bare`: the working directory is the git dir unless `GIT_DIR` says
/// otherwise, and there is no work tree.
fn bare(cx: &mut Context, stderr: &mut dyn Write) -> Result<(), u8> {
    if cx.env.var(vars::GIT_DIR).is_none() {
        let cwd = match cx.env.cwd() {
            // git takes `getcwd()`, which is a real path on Unix already
            // and, from Git for Windows, has the long names and `/`.
            Ok(cwd) if cfg!(windows) => {
                fs::canonicalize(cwd).map_or_else(|_| git_form(cwd), |real| git_form(&real))
            }
            Ok(cwd) => git_form(cwd),
            Err(e) => {
                let message = format!(
                    "unable to get current working directory: {}",
                    path::os_error_message(e)
                );
                let _ = stderr.write_all(&report_line("fatal", message.as_bytes()));
                return Err(FATAL);
            }
        };
        cx.env.set_var(vars::GIT_DIR, cwd.into_os_string());
    }
    cx.force_bare = true;
    cx.env.set_var(vars::GIT_IMPLICIT_WORK_TREE, "0");
    Ok(())
}

/// A directory the OS gave, as git names it (on Windows, without the
/// `\\?\` prefix `canonicalize` adds).
fn git_form(dir: &Path) -> std::path::PathBuf {
    let bytes = path::from_os(dir);
    path::to_os(&bytes).map_or_else(|_| dir.to_owned(), std::borrow::Cow::into_owned)
}

/// Set up the repository from `cx`, as git sets it up for a command, asking
/// for the installed git's runtime prefix if an include or `safe.directory`
/// uses `%(prefix)/`.
pub(crate) fn setup(
    cx: &Context,
    uses_repository: bool,
    stderr: &mut dyn Write,
) -> Result<Discovery, String> {
    let mut opts = Options::from_env(&cx.env).map_err(|e| e.to_string())?;
    opts.locations =
        Locations::from_env(&cx.env, cx.system_config.as_deref()).map_err(|e| e.to_string())?;
    opts.force_bare = cx.force_bare;
    opts.repository_settings = uses_repository;
    let found = repo::discover_with_warnings(&opts);
    if !matches!(found.result, Err(DiscoverError::NoRuntimePrefix(_))) {
        return Ok(found);
    }
    let prefix = grft_core::install::runtime_prefix(&cx.env, stderr).map_err(|e| e.to_string())?;
    opts.interpolation.runtime_prefix = Some(prefix);
    Ok(repo::discover_with_warnings(&opts))
}

/// Resolved object directory path on disk alongside its display form.
pub(crate) struct ObjectsDir {
    pub fs_path: std::path::PathBuf,
    pub display: Vec<u8>,
}

/// Resolves the repository's `objects` directory (respecting
/// `GIT_OBJECT_DIRECTORY`).
pub(crate) fn objects_dir(
    repo: &repo::Repository,
    env: &Environment,
) -> Result<ObjectsDir, String> {
    let display = match env.var(vars::GIT_OBJECT_DIRECTORY) {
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
    let joined = path::join(repo.cwd(), &display);
    let fs_path = path::to_os(&joined)
        .map(std::borrow::Cow::into_owned)
        .map_err(|e| {
            format!(
                "Invalid path '{}': {}",
                String::from_utf8_lossy(&joined),
                path::os_error_message(&e)
            )
        })?;
    Ok(ObjectsDir { fs_path, display })
}

/// Maximum number of nested annotated tags peeled before stopping.
const MAX_TAG_PEEL_DEPTH: usize = 64;

/// Default abbreviated object ID length when `--abbrev` or `--short` is passed
/// without a specific count.
pub(crate) const DEFAULT_ABBREV_LEN: usize = 7;

/// Minimum abbreviated object ID length git accepts.
pub(crate) const MIN_ABBREV_LEN: usize = 4;

/// Opens the repository's reference store.
pub(crate) fn ref_store(repo: &Repository) -> Result<RefStore, String> {
    let to_fs_path = |raw: &[u8]| -> Result<std::path::PathBuf, String> {
        let joined = path::join(repo.cwd(), raw);
        path::to_os(&joined)
            .map(std::borrow::Cow::into_owned)
            .map_err(|e| {
                format!(
                    "Invalid path '{}': {}",
                    String::from_utf8_lossy(&joined),
                    path::os_error_message(&e)
                )
            })
    };
    let git_dir = to_fs_path(repo.git_dir())?;
    let common_dir = to_fs_path(repo.common_dir())?;
    let backend = match repo.ref_storage() {
        RefStorage::Files => RefBackend::Files,
        RefStorage::Reftable => RefBackend::Reftable,
    };
    Ok(RefStore::open_with_backend(
        git_dir,
        common_dir,
        repo.object_format(),
        backend,
    ))
}

/// Opens the repository's object database (respecting `GIT_OBJECT_DIRECTORY`,
/// `GIT_ALTERNATE_OBJECT_DIRECTORIES`, `GIT_SHALLOW_FILE`,
/// `core.multiPackIndex`, and `core.commitGraph`).
pub(crate) fn open_odb(repo: &Repository, env: &Environment) -> Result<Odb, String> {
    let dir = objects_dir(repo, env)?;
    let mut alt_dirs = Vec::new();
    if let Some(raw_alts) = env.var(vars::GIT_ALTERNATE_OBJECT_DIRECTORIES)
        && !raw_alts.is_empty()
    {
        let entries = grft_core::odb::parse_alternate_env_list(raw_alts.as_encoded_bytes())
            .map_err(|e| e.to_string())?;
        for raw_entry in entries {
            let joined = path::join(repo.cwd(), &raw_entry);
            let os_path = path::to_os(&joined)
                .map(std::borrow::Cow::into_owned)
                .map_err(|e| {
                    format!(
                        "Invalid path '{}': {}",
                        String::from_utf8_lossy(&joined),
                        path::os_error_message(&e)
                    )
                })?;
            alt_dirs.push(os_path);
        }
    }
    Ok(Odb::open(dir.fs_path, repo.object_format())
        .with_alternate_dirs(alt_dirs)
        .with_multi_pack_index(repo.multi_pack_index())
        .with_commit_graph(repo.commit_graph())
        .with_shallow_file(repo.shallow_file()))
}

/// Peels an annotated tag chain starting at `oid`, returning `Some(target)` if
/// `oid` is an annotated tag, or `None` if `oid` is a non-tag or missing.
pub(crate) fn peel_tag(
    odb: &Odb,
    format: ObjectFormat,
    oid: ObjectId,
) -> Result<Option<ObjectId>, String> {
    let mut current = oid;
    let mut depth = 0usize;
    loop {
        if odb.commit_graph_entry(&current).is_some() {
            return Ok((depth > 0).then_some(current));
        }
        let obj = match odb.read_object(&current) {
            Ok(obj) => obj,
            Err(OdbError::NotFound(_)) => {
                return if depth == 0 {
                    Ok(None)
                } else {
                    Err(format!("missing object {current}"))
                };
            }
            Err(err) => return Err(err.to_string()),
        };
        if obj.kind != ObjectType::Tag {
            return Ok((depth > 0).then_some(current));
        }
        depth += 1;
        if depth > MAX_TAG_PEEL_DEPTH {
            return Err("tag peel depth exceeded".to_owned());
        }
        let tag = Tag::parse(format, &obj.data).map_err(|e| e.to_string())?;
        current = tag.object;
    }
}

/// Formats `oid` as lowercase hex, truncated to `abbrev` characters when set.
pub(crate) fn format_oid(oid: &ObjectId, abbrev: Option<usize>) -> String {
    let hex = oid.to_string();
    match abbrev {
        Some(len) if len < hex.len() => hex[..len].to_owned(),
        _ => hex,
    }
}

/// Writes `fatal: <message>\n` to `stderr` and returns [`FATAL`].
pub(crate) fn fatal_bytes(stderr: &mut dyn Write, message: &[u8]) -> u8 {
    let _ = stderr.write_all(&report_line("fatal", message));
    FATAL
}

fn not_implemented(stderr: &mut dyn Write, what: Option<&[u8]>) -> u8 {
    match what {
        Some(what) => {
            let line = [b"grft: '", what, b"' is not implemented yet\n"].concat();
            let _ = stderr.write_all(&line);
        }
        None => {
            let _ = stderr.write_all(b"grft: usage is not implemented yet\n");
        }
    }
    1
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io;
    use std::path::PathBuf;

    fn env(vars: &[(&str, &str)]) -> Environment {
        Environment::new(
            vars.iter().map(|(k, v)| ((*k).into(), (*v).into())),
            Ok(PathBuf::from("/")),
        )
    }

    /// Run `args` after a program name; the exit code, stdout and stderr.
    fn run_with(args: &[&str], env: &Environment) -> (u8, String, String) {
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let argv = std::iter::once("grft").chain(args.iter().copied());
        let code = run(argv.map(OsString::from), env, &mut out, &mut err);
        (
            code,
            String::from_utf8(out).unwrap(),
            String::from_utf8(err).unwrap(),
        )
    }

    /// A writer whose every write fails, as a full disk does.
    struct Full;

    impl Write for Full {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::Error::other("no space left on device"))
        }
        fn flush(&mut self) -> io::Result<()> {
            Err(io::Error::other("no space left on device"))
        }
    }

    #[test]
    fn version_prints_the_version_line() {
        for flag in ["--version", "-v", "version"] {
            let got = run_with(&[flag], &env(&[]));
            assert_eq!(
                got,
                (0, format!("{}\n", grft_core::version_line()), String::new())
            );
        }
    }

    #[test]
    fn version_to_a_full_stdout_still_succeeds() {
        let mut err = Vec::new();
        let argv = ["grft", "--version"].map(OsString::from);
        assert_eq!(run(argv, &env(&[]), &mut Full, &mut err), 0);
        assert!(err.is_empty());
    }

    #[test]
    fn exec_path_reads_the_given_environment() {
        let got = run_with(&["--exec-path"], &env(&[("GIT_EXEC_PATH", "/x")]));
        assert_eq!(got, (0, "/x\n".into(), String::new()));
    }

    #[test]
    fn exec_path_to_a_full_stdout_still_succeeds() {
        let mut err = Vec::new();
        let argv = ["grft", "--exec-path"].map(OsString::from);
        let code = run(argv, &env(&[("GIT_EXEC_PATH", "/x")]), &mut Full, &mut err);
        assert_eq!(code, 0);
        assert!(err.is_empty());
    }

    #[test]
    fn exec_path_errors_are_fatal() {
        let got = run_with(&["--exec-path"], &env(&[("GRFT_GIT", "git")]));
        assert_eq!(
            got,
            (
                128,
                String::new(),
                "fatal: GRFT_GIT must name git by its absolute path, not 'git'\n".into()
            )
        );
    }

    #[test]
    fn the_later_of_two_variables_counts() {
        let got = run_with(
            &["--exec-path"],
            &env(&[("GIT_EXEC_PATH", "/x"), ("GIT_EXEC_PATH", "/y")]),
        );
        assert_eq!(got.1, "/y\n");
    }

    #[test]
    fn anything_else_is_not_implemented() {
        for (args, expected) in [
            (&[][..], "grft: usage is not implemented yet\n"),
            (&["status"], "grft: 'status' is not implemented yet\n"),
            (
                &["--exec-path=/y"],
                "grft: '--exec-path=/y' is not implemented yet\n",
            ),
            (
                &["--html-path"],
                "grft: '--html-path' is not implemented yet\n",
            ),
            (
                &["rev-parse", "--parseopt"],
                "grft: 'rev-parse --parseopt' is not implemented yet\n",
            ),
        ] {
            let got = run_with(args, &env(&[("GIT_EXEC_PATH", "/x")]));
            assert_eq!(got, (1, String::new(), expected.into()), "{args:?}");
        }
    }

    /// git 2.56.1 run from a directory that was removed says this.
    #[test]
    fn a_working_directory_that_cannot_be_read_is_fatal() {
        let env = Environment::new([], Err(io::ErrorKind::NotFound.into()));
        let got = run_with(&["rev-parse", "--git-dir"], &env);
        assert_eq!(
            got,
            (
                128,
                String::new(),
                "fatal: Unable to read current working directory: No such file or directory\n"
                    .into()
            )
        );
    }

    #[cfg(unix)]
    #[test]
    fn an_argument_that_is_not_unicode_is_no_panic() {
        use std::os::unix::ffi::OsStringExt;
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let argv = [OsString::from("grft"), OsString::from_vec(vec![0xff, b'x'])];
        assert_eq!(run(argv, &env(&[]), &mut out, &mut err), 1);
        assert_eq!(err, b"grft: '\xffx' is not implemented yet\n");
    }

    #[cfg(windows)]
    #[test]
    fn windows_variable_names_ignore_case() {
        let got = run_with(&["--exec-path"], &env(&[("git_exec_path", "/x")]));
        assert_eq!(got.1, "/x\n");
    }

    #[cfg(unix)]
    #[test]
    fn unix_variable_names_are_exact() {
        let got = run_with(&["--exec-path"], &env(&[("git_exec_path", "/x")]));
        assert_eq!(got.0, 128);
    }
}
