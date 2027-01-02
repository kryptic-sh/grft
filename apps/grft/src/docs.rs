//! `--completions <SHELL>`, `--man` and `--man-dir <DIR>`, which the packages
//! run for the files they install. git has none of them, so each is taken
//! only as the whole command line; every other line goes to
//! [`grft_command::run`] untouched.
//!
//! The scripts and pages come from a clap model of what grft implements. The
//! model parses nothing: `run` reads its arguments by hand, as git does.

use std::ffi::OsString;
use std::io::{
    self,
    Write,
};
use std::path::{
    Path,
    PathBuf,
};
use std::process::ExitCode;

use clap::{
    Arg,
    ArgAction,
    Command,
};
use clap_complete::Shell;

/// The three flags, without their `--`.
const COMPLETIONS: &str = "completions";
const MAN: &str = "man";
const MAN_DIR: &str = "man-dir";

/// A command line that asks for one of these files.
pub enum Request {
    Completions(Shell),
    Man,
    ManDir(PathBuf),
}

impl Request {
    /// What `args`, the command line after the program name, asks for; `None`
    /// leaves it to git's parsing.
    pub fn from_args(args: impl IntoIterator<Item = OsString>) -> Option<Self> {
        // The longest request is a flag and its value: a third argument
        // makes the line something else.
        let args: Vec<OsString> = args.into_iter().take(3).collect();
        let (flag, values) = args.split_first()?;
        match (flag.to_str()?.strip_prefix("--")?, values) {
            (COMPLETIONS, [shell]) => shell.to_str()?.parse().ok().map(Self::Completions),
            (MAN, []) => Some(Self::Man),
            (MAN_DIR, [dir]) => Some(Self::ManDir(dir.into())),
            _ => None,
        }
    }

    /// Print or write what was asked for.
    pub fn run(&self) -> ExitCode {
        match self.answer() {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                let _ = writeln!(io::stderr().lock(), "grft: {e}");
                ExitCode::FAILURE
            }
        }
    }

    fn answer(&self) -> io::Result<()> {
        match self {
            Self::Completions(shell) => print(&completions(*shell)),
            Self::Man => man().and_then(|page| print(&page)),
            Self::ManDir(dir) => write_man_pages(dir).map_err(|e| {
                io::Error::new(
                    e.kind(),
                    format!("cannot write man pages into '{}': {e}", dir.display()),
                )
            }),
        }
    }
}

fn print(bytes: &[u8]) -> io::Result<()> {
    let mut stdout = io::stdout().lock();
    stdout.write_all(bytes)?;
    stdout.flush()
}

fn completions(shell: Shell) -> Vec<u8> {
    // `generate` panics on a failed write, such as to a closed pipe, so it
    // writes into a buffer.
    let mut script = Vec::new();
    clap_complete::generate(shell, &mut command(), "grft", &mut script);
    script
}

/// The root page, `grft.1`.
fn man() -> io::Result<Vec<u8>> {
    let mut page = Vec::new();
    clap_mangen::Man::new(command()).render(&mut page)?;
    Ok(page)
}

/// `grft.1` and a `grft-<command>.1` per command, into the directory `dir`.
fn write_man_pages(dir: &Path) -> io::Result<()> {
    // An empty `dir` would join to bare file names, in the working directory.
    if !dir.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::NotADirectory,
            "not a directory",
        ));
    }
    clap_mangen::generate_to(command(), dir)
}

/// What grft implements, as clap describes a command line. This module's tests
/// check the names against the parser's tables, and which global options take a
/// value against the parser. They cannot see an option the parser handles only
/// in the arm for names outside its tables, such as a new `=`-only spelling.
fn command() -> Command {
    Command::new("grft")
        .version(env!("CARGO_PKG_VERSION"))
        .about(env!("CARGO_PKG_DESCRIPTION"))
        .long_about(
            "grft is a git-compatible command line. The options and commands listed here \
             are the ones implemented so far; grft refuses the rest of git's.",
        )
        .disable_help_flag(true)
        .disable_help_subcommand(true)
        .disable_version_flag(true)
        .arg(
            value("C", "path", "Change into <path> before doing anything else")
                .short('C')
                .action(ArgAction::Append),
        )
        .arg(
            value("c", "name=value", "Set a configuration value for this run")
                .short('c')
                .action(ArgAction::Append),
        )
        .arg(value("git-dir", "path", "Use <path> as the git directory").long("git-dir"))
        .arg(value("work-tree", "path", "Use <path> as the work tree").long("work-tree"))
        .arg(flag(
            "bare",
            "Treat the repository as bare, with no work tree",
        ))
        .arg(flag(
            "exec-path",
            "Print the directory of git's helper programs",
        ))
        .arg(flag("version", "Print the version").short('v'))
        .arg(
            value(
                COMPLETIONS,
                "SHELL",
                "Print the completion script for SHELL; only as the whole command line",
            )
            .long(COMPLETIONS)
            .value_parser(clap::value_parser!(Shell)),
        )
        .arg(flag(
            MAN,
            "Print the man page; only as the whole command line",
        ))
        .arg(
            value(
                MAN_DIR,
                "DIR",
                "Write every man page into DIR; only as the whole command line",
            )
            .long(MAN_DIR),
        )
        .subcommand(Command::new("version").about("Print the version"))
        .subcommand(cat_file())
        .subcommand(config())
        .subcommand(count_objects())
        .subcommand(describe())
        .subcommand(for_each_ref())
        .subcommand(hash_object())
        .subcommand(log())
        .subcommand(ls_tree())
        .subcommand(merge_base())
        .subcommand(name_rev())
        .subcommand(rev_list())
        .subcommand(rev_parse())
        .subcommand(show())
        .subcommand(show_ref())
        .subcommand(symbolic_ref())
        .subcommand(verify_pack())
}

fn for_each_ref() -> Command {
    Command::new("for-each-ref")
        .about("Output information on each ref")
        .arg(value("format", "format", "Format to use for the output").long("format"))
        .arg(value("count", "n", "Show only <n> matched refs").long("count"))
        .arg(
            value("sort", "key", "Field name to sort on")
                .long("sort")
                .action(ArgAction::Append),
        )
}

fn hash_object() -> Command {
    Command::new("hash-object")
        .about("Compute an object ID and optionally write the object")
        .arg(value("t", "type", "Object type (default blob)").short('t'))
        .arg(short_flag(
            "w",
            'w',
            "Write the object into the object database",
        ))
        .arg(flag("stdin", "Read the object from standard input"))
        .arg(flag("stdin-paths", "Read file names from standard input"))
        .arg(flag("no-filters", "Hash the content as it is"))
        .arg(flag("literally", "Do not check the object's format"))
        .arg(
            value(
                "path",
                "file",
                "Process the content as if it were at <file>",
            )
            .long("path"),
        )
}

fn log() -> Command {
    Command::new("log")
        .about("Show commit logs")
        .arg(flag(
            "all",
            "Pretend as if all the refs in refs/ are listed",
        ))
        .arg(
            value(
                "branches",
                "pattern",
                "Pretend as if all branches are listed",
            )
            .long("branches")
            .num_args(0..=1)
            .require_equals(true),
        )
        .arg(
            value("tags", "pattern", "Pretend as if all tags are listed")
                .long("tags")
                .num_args(0..=1)
                .require_equals(true),
        )
        .arg(
            value("remotes", "pattern", "Pretend as if all remotes are listed")
                .long("remotes")
                .num_args(0..=1)
                .require_equals(true),
        )
        .arg(flag("not", "Reverses the meaning of the ^ prefix"))
        .arg(
            value("max-count", "n", "Limit the number of commits to output")
                .short('n')
                .long("max-count"),
        )
        .arg(
            value(
                "skip",
                "n",
                "Skip <n> commits before starting to show output",
            )
            .long("skip"),
        )
        .arg(flag("reverse", "Output the commits in reverse order"))
        .arg(flag(
            "first-parent",
            "Follow only the first parent commit upon seeing a merge",
        ))
        .arg(flag("merges", "Print only merge commits"))
        .arg(flag(
            "no-merges",
            "Do not print commits with more than one parent",
        ))
        .arg(flag("topo-order", "Show commits in topological order"))
        .arg(flag("date-order", "Show commits in commit timestamp order"))
        .arg(flag(
            "author-date-order",
            "Show commits in author timestamp order",
        ))
        .arg(flag("parents", "Print also the parents of the commit"))
        .arg(flag("boundary", "Output excluded boundary commits"))
        .arg(flag(
            "ancestry-path",
            "Limit to commits directly on the ancestry chain",
        ))
        .arg(flag(
            "abbrev-commit",
            "Show only a prefix of the full object name",
        ))
        .arg(flag("no-abbrev-commit", "Show the full object name"))
        .arg(
            value("abbrev", "n", "Use <n> digits to display object names")
                .long("abbrev")
                .num_args(0..=1)
                .require_equals(true),
        )
        .arg(flag("no-abbrev", "Do not abbreviate object names"))
        .arg(flag(
            "oneline",
            "Shorthand for --pretty=oneline and --abbrev-commit",
        ))
        .arg(
            value(
                "pretty",
                "format",
                "Pretty-print the contents of the commit logs",
            )
            .long("pretty")
            .num_args(0..=1)
            .require_equals(true),
        )
        .arg(
            value(
                "format",
                "format",
                "Pretty-print the contents of the commit logs",
            )
            .long("format"),
        )
        .arg(value("date", "mode", "Show dates in a specific format").long("date"))
        .arg(flag("no-decorate", "Do not decorate commits"))
}

fn show() -> Command {
    Command::new("show")
        .about("Show various types of objects")
        .arg(short_flag("no-patch", 's', "Suppress diff output").long("no-patch"))
        .arg(flag(
            "oneline",
            "Shorthand for --pretty=oneline and --abbrev-commit",
        ))
        .arg(
            value(
                "pretty",
                "format",
                "Pretty-print the contents of the commit logs",
            )
            .long("pretty")
            .num_args(0..=1)
            .require_equals(true),
        )
        .arg(
            value(
                "format",
                "format",
                "Pretty-print the contents of the commit logs",
            )
            .long("format"),
        )
        .arg(value("date", "mode", "Show dates in a specific format").long("date"))
        .arg(flag(
            "abbrev-commit",
            "Show only a prefix of the full object name",
        ))
        .arg(flag("no-abbrev-commit", "Show the full object name"))
        .arg(
            value("abbrev", "n", "Use <n> digits to display object names")
                .long("abbrev")
                .num_args(0..=1)
                .require_equals(true),
        )
        .arg(flag("no-abbrev", "Do not abbreviate object names"))
        .arg(flag("parents", "Print also the parents of the commit"))
        .arg(flag("no-decorate", "Do not decorate commits"))
}

fn ls_tree() -> Command {
    Command::new("ls-tree")
        .about("List the contents of a tree object")
        .arg(short_flag("d", 'd', "Only show trees"))
        .arg(short_flag("r", 'r', "Recurse into subtrees"))
        .arg(short_flag("t", 't', "Show trees when recursing"))
        .arg(short_flag("z", 'z', "Terminate entries with NUL byte"))
        .arg(short_flag("long", 'l', "Include object size").long("long"))
        .arg(flag("name-only", "List only filenames"))
        .arg(flag("name-status", "List only filenames"))
        .arg(flag("object-only", "List only objects"))
        .arg(flag("full-name", "Use full path names"))
        .arg(flag(
            "full-tree",
            "List entire tree; not just current directory",
        ))
        .arg(value("format", "format", "Format to use for the output").long("format"))
        .arg(
            value("abbrev", "n", "Use <n> digits to display object names")
                .long("abbrev")
                .num_args(0..=1)
                .require_equals(true),
        )
}

fn describe() -> Command {
    Command::new("describe")
        .about("Give an object a human readable name based on an available ref")
        .arg(flag("all", "Use any ref"))
        .arg(flag("tags", "Use any tag, even unannotated"))
        .arg(flag("long", "Always use long format"))
        .arg(flag("first-parent", "Only follow first parent"))
        .arg(
            value("abbrev", "n", "Use <n> digits to display object names")
                .long("abbrev")
                .num_args(0..=1)
                .require_equals(true),
        )
        .arg(flag("exact-match", "Only output exact matches"))
        .arg(value("candidates", "n", "Consider <n> most recent tags").long("candidates"))
        .arg(
            value("match", "pattern", "Only consider tags matching <pattern>")
                .long("match")
                .action(ArgAction::Append),
        )
        .arg(
            value(
                "exclude",
                "pattern",
                "Do not consider tags matching <pattern>",
            )
            .long("exclude")
            .action(ArgAction::Append),
        )
        .arg(flag("always", "Show abbreviated commit object as fallback"))
}

fn merge_base() -> Command {
    Command::new("merge-base")
        .about("Find as good common ancestors as possible for a merge")
        .arg(short_flag("all", 'a', "Output all common ancestors").long("all"))
        .arg(flag("octopus", "Find ancestors for a single n-way merge"))
        .arg(flag(
            "is-ancestor",
            "Is the first one ancestor of the other?",
        ))
        .arg(flag("independent", "List revs not reachable from others"))
}

fn name_rev() -> Command {
    Command::new("name-rev")
        .about("Find symbolic names for given revs")
        .arg(flag(
            "name-only",
            "Print only ref-based names (no object names)",
        ))
        .arg(flag("tags", "Only use tags to name the commits"))
        .arg(
            value("refs", "pattern", "Only use refs matching <pattern>")
                .long("refs")
                .action(ArgAction::Append),
        )
        .arg(
            value("exclude", "pattern", "Ignore refs matching <pattern>")
                .long("exclude")
                .action(ArgAction::Append),
        )
        .arg(flag("all", "List all commits reachable from all refs"))
        .arg(flag(
            "undefined",
            "Allow to print `undefined` names (default)",
        ))
        .arg(flag("no-undefined", "Die when a reference is undefined"))
        .arg(flag("always", "Show abbreviated commit object as fallback"))
}

fn rev_list() -> Command {
    Command::new("rev-list")
        .about("Lists commit objects in reverse chronological order")
        .arg(flag(
            "all",
            "Pretend as if all the refs in refs/ are listed",
        ))
        .arg(
            value(
                "branches",
                "pattern",
                "Pretend as if all branches are listed",
            )
            .long("branches")
            .num_args(0..=1)
            .require_equals(true),
        )
        .arg(
            value("tags", "pattern", "Pretend as if all tags are listed")
                .long("tags")
                .num_args(0..=1)
                .require_equals(true),
        )
        .arg(
            value("remotes", "pattern", "Pretend as if all remotes are listed")
                .long("remotes")
                .num_args(0..=1)
                .require_equals(true),
        )
        .arg(flag("not", "Reverses the meaning of the ^ prefix"))
        .arg(
            value("max-count", "n", "Limit the number of commits to output")
                .short('n')
                .long("max-count"),
        )
        .arg(
            value(
                "skip",
                "n",
                "Skip <n> commits before starting to show output",
            )
            .long("skip"),
        )
        .arg(flag("reverse", "Output the commits in reverse order"))
        .arg(flag(
            "count",
            "Print a number stating how many commits would have been listed",
        ))
        .arg(flag(
            "first-parent",
            "Follow only the first parent commit upon seeing a merge",
        ))
        .arg(flag("merges", "Print only merge commits"))
        .arg(flag(
            "no-merges",
            "Do not print commits with more than one parent",
        ))
        .arg(flag("topo-order", "Show commits in topological order"))
        .arg(flag("date-order", "Show commits in commit timestamp order"))
        .arg(flag(
            "author-date-order",
            "Show commits in author timestamp order",
        ))
        .arg(flag("parents", "Print also the parents of the commit"))
        .arg(flag("boundary", "Output excluded boundary commits"))
        .arg(flag(
            "abbrev-commit",
            "Show only a prefix of the full object name",
        ))
        .arg(
            value("abbrev", "n", "Use <n> digits to display object names")
                .long("abbrev")
                .num_args(0..=1)
                .require_equals(true),
        )
        .arg(flag("no-abbrev", "Do not abbreviate object names"))
        .arg(flag(
            "oneline",
            "Shorthand for --abbrev-commit and first line of commit message",
        ))
        .arg(flag(
            "ancestry-path",
            "Limit to commits directly on the ancestry chain",
        ))
}

fn show_ref() -> Command {
    Command::new("show-ref")
        .about("List references in a local repository")
        .arg(flag(
            "head",
            "Show the HEAD reference, even if it would be filtered out",
        ))
        .arg(flag("branches", "Only show branches"))
        .arg(flag("heads", "Only show branches"))
        .arg(flag("tags", "Only show tags"))
        .arg(short_flag("dereference", 'd', "Dereference tags into object IDs").long("dereference"))
        .arg(
            value("hash", "n", "Only show object ID hash using <n> digits")
                .short('s')
                .long("hash")
                .num_args(0..=1)
                .require_equals(true),
        )
        .arg(
            value("abbrev", "n", "Use <n> digits to display object names")
                .long("abbrev")
                .num_args(0..=1)
                .require_equals(true),
        )
        .arg(flag(
            "verify",
            "Stricter reference checking, requires exact ref path",
        ))
        .arg(flag(
            "exists",
            "Check for reference existence without resolving",
        ))
        .arg(short_flag("quiet", 'q', "Do not print results to stdout").long("quiet"))
}

fn symbolic_ref() -> Command {
    Command::new("symbolic-ref")
        .about("Read symbolic refs")
        .arg(short_flag("quiet", 'q', "Suppress error message for non-symbolic refs").long("quiet"))
        .arg(flag("short", "Shorten ref output"))
        .arg(flag("recurse", "Recursively dereference (default)"))
}

fn count_objects() -> Command {
    Command::new("count-objects")
        .about("Count unpacked number of objects and their disk consumption")
        .arg(short_flag("verbose", 'v', "Be verbose").long("verbose"))
        .arg(
            short_flag(
                "human-readable",
                'H',
                "Print sizes in human readable format",
            )
            .long("human-readable"),
        )
}

fn verify_pack() -> Command {
    Command::new("verify-pack")
        .about("Validate packed Git archive files")
        .arg(short_flag("verbose", 'v', "Verbose").long("verbose"))
        .arg(short_flag("stat-only", 's', "Show statistics only").long("stat-only"))
        .arg(
            value("object-format", "hash", "Specify the hash algorithm to use")
                .long("object-format"),
        )
}

fn cat_file() -> Command {
    Command::new("cat-file")
        .about("Provide contents or details of repository objects")
        .arg(short_flag("e", 'e', "Check if <object> exists"))
        .arg(short_flag("p", 'p', "Pretty-print <object> content"))
        .arg(short_flag("t", 't', "Show object type"))
        .arg(short_flag("s", 's', "Show object size"))
}

fn config() -> Command {
    Command::new("config")
        .about("Get and set repository or global options")
        .arg(flag("global", "Use global config file"))
        .arg(flag("system", "Use system config file"))
        .arg(flag("local", "Use repository config file"))
        .arg(flag("worktree", "Use per-worktree config file"))
        .arg(
            value("file", "file", "Use given config file")
                .short('f')
                .long("file"),
        )
        .arg(value("blob", "blob-id", "Read config from given blob object").long("blob"))
        .arg(flag("get", "Get value: name [<value-pattern>]"))
        .arg(flag("get-all", "Get all values: key [<value-pattern>]"))
        .arg(short_flag("list", 'l', "List all").long("list"))
        .arg(short_flag("null", 'z', "Terminate values with NUL byte").long("null"))
        .arg(flag("name-only", "Show variable names only"))
        .arg(flag("show-origin", "Show origin of config"))
        .arg(flag("show-scope", "Show scope of config"))
        .arg(
            value("type", "type", "Value is given this type")
                .short('t')
                .long("type"),
        )
        .arg(flag("no-type", "Clear the configured value type"))
        .arg(flag("bool", "Value is \"true\" or \"false\""))
        .arg(flag("int", "Value is decimal number"))
        .arg(flag("bool-or-int", "Value is --bool or --int"))
        .arg(flag("path", "Value is a path (file or directory name)"))
        .arg(
            value(
                "default",
                "value",
                "With --get, use default value when missing",
            )
            .long("default"),
        )
        .arg(flag("includes", "Respect include directives on lookup"))
        .arg(flag(
            "no-includes",
            "Do not respect include directives on lookup",
        ))
}

fn short_flag(id: &'static str, short: char, help: &'static str) -> Arg {
    Arg::new(id)
        .short(short)
        .help(help)
        .action(ArgAction::SetTrue)
}

fn rev_parse() -> Command {
    Command::new("rev-parse")
        .about("Answer questions about the repository")
        .arg(flag("git-dir", "Print the git directory"))
        .arg(flag(
            "absolute-git-dir",
            "Print the git directory as an absolute path",
        ))
        .arg(flag(
            "git-common-dir",
            "Print the directory the work trees share",
        ))
        .arg(flag(
            "show-toplevel",
            "Print the root directory of the work tree",
        ))
        .arg(flag(
            "show-prefix",
            "Print the current directory's path within the work tree",
        ))
        .arg(flag(
            "show-cdup",
            "Print the way up to the root of the work tree",
        ))
        .arg(flag(
            "is-inside-git-dir",
            "Print whether this is inside the git directory",
        ))
        .arg(flag(
            "is-inside-work-tree",
            "Print whether this is inside a work tree",
        ))
        .arg(flag(
            "is-bare-repository",
            "Print whether the repository is bare",
        ))
        .arg(flag(
            "is-shallow-repository",
            "Print whether the repository is shallow",
        ))
        .arg(flag("show-ref-format", "Print how the refs are stored"))
        .arg(
            value(
                "show-object-format",
                "mode",
                "Print the hash algorithm of the object IDs",
            )
            .long("show-object-format")
            .num_args(0..=1)
            .require_equals(true)
            .value_parser(["storage", "input", "output", "compat"]),
        )
        .arg(flag(
            "verify",
            "Verify that exactly one parameter is provided",
        ))
        .arg(
            short_flag(
                "quiet",
                'q',
                "Only meaningful with --verify; do not output an error message",
            )
            .long("quiet"),
        )
        .arg(flag(
            "symbolic",
            "Output object names in a form close to the original input",
        ))
        .arg(flag(
            "symbolic-full-name",
            "Output full refnames for symbolic refs",
        ))
        .arg(
            value(
                "abbrev-ref",
                "mode",
                "Output a non-ambiguous short name of the object's name",
            )
            .long("abbrev-ref")
            .num_args(0..=1)
            .require_equals(true)
            .value_parser(["strict", "loose"]),
        )
        .arg(
            value(
                "short",
                "length",
                "Abbreviate object names to at least <length> hex digits",
            )
            .long("short")
            .num_args(0..=1)
            .require_equals(true),
        )
}

/// An option `--<name>` that takes no value.
fn flag(name: &'static str, help: &'static str) -> Arg {
    Arg::new(name)
        .long(name)
        .help(help)
        .action(ArgAction::SetTrue)
}

/// An option that takes a value; the caller names it on the command line.
fn value(id: &'static str, value_name: &'static str, help: &'static str) -> Arg {
    Arg::new(id)
        .value_name(value_name)
        .help(help)
        .action(ArgAction::Set)
}

#[cfg(test)]
mod tests {
    use std::collections::{
        BTreeMap,
        BTreeSet,
    };
    use std::fs;

    use grft_command::Environment;

    use super::*;

    /// The names `arg` is given by.
    fn names(arg: &Arg) -> impl Iterator<Item = String> {
        let long = arg.get_long().map(|long| format!("--{long}"));
        let short = arg.get_short().map(|short| format!("-{short}"));
        long.into_iter().chain(short)
    }

    /// The names of all of `command`'s options.
    fn options(command: &Command) -> BTreeSet<String> {
        command.get_arguments().flat_map(names).collect()
    }

    /// The page of `command` and of every command under it.
    fn pages(command: &Command, into: &mut BTreeSet<String>) {
        let name = command
            .get_display_name()
            .unwrap_or_else(|| command.get_name());
        assert!(into.insert(format!("{name}.1")), "two pages named {name}");
        for sub in command.get_subcommands().filter(|sub| !sub.is_hide_set()) {
            pages(sub, into);
        }
    }

    #[test]
    fn the_model_is_a_valid_command() {
        command().debug_assert();
    }

    #[test]
    fn the_model_lists_what_the_parser_takes() {
        let command = command();
        let mut global: BTreeSet<String> = grft_command::global_option_names()
            .map(String::from)
            .collect();
        global.extend([COMPLETIONS, MAN, MAN_DIR].map(|name| format!("--{name}")));
        assert_eq!(options(&command), global);
        let model: BTreeMap<&str, BTreeSet<String>> = command
            .get_subcommands()
            .map(|sub| (sub.get_name(), options(sub)))
            .collect();
        let parser: BTreeMap<&str, BTreeSet<String>> = grft_command::command_names()
            .map(|(name, options)| (name, options.into_iter().map(String::from).collect()))
            .collect();
        assert_eq!(model, parser);
    }

    /// A global option that takes a value is a usage error on its own.
    #[test]
    fn the_model_takes_a_value_where_the_parser_does() {
        let command = command();
        // No config file to read, and an exec path without asking git.
        let env = Environment::new(
            [("GIT_CONFIG_NOSYSTEM", "1"), ("GIT_EXEC_PATH", "/x")]
                .map(|(name, value)| (name.into(), value.into())),
            Ok(PathBuf::from("/")),
        );
        for name in grft_command::global_option_names() {
            let arg = command
                .get_arguments()
                .find(|arg| names(arg).any(|n| n == name))
                .unwrap();
            let argv = ["grft", name].map(OsString::from);
            let code = grft_command::run(argv, &env, &mut Vec::new(), &mut Vec::new());
            assert_eq!(
                code == 129,
                arg.get_action().takes_values(),
                "{name}: {code}"
            );
        }
    }

    #[test]
    fn man_dir_writes_a_page_per_command_and_the_root_page_is_man() {
        let dir = tempfile::tempdir().unwrap();
        Request::ManDir(dir.path().into()).answer().unwrap();
        let written: BTreeSet<String> = fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        let mut tree = command();
        tree.build();
        let mut expected = BTreeSet::new();
        pages(&tree, &mut expected);
        assert_eq!(written, expected);
        for page in &written {
            assert!(
                !fs::read(dir.path().join(page)).unwrap().is_empty(),
                "{page}"
            );
        }
        assert_eq!(fs::read(dir.path().join("grft.1")).unwrap(), man().unwrap());
    }
}
