//! Runs the same git commands with grft and with real git and compares what
//! each does, for git-compatibility regression testing, as
//! `tmxr-compat-oracle` does for tmxr against tmux.
//!
//! A case (TOML, `corpus/`) builds a fixture with real git, then for each
//! side puts a fresh copy of it at the same path, runs the case's commands,
//! and compares each command's stdout, stderr and exit status, and the state
//! the repository is left in, read back with real git. A case may also pin
//! the values its last command must produce, which is how the corpus still
//! checks grft where no git is given.

pub mod inventory;
mod process;
mod sandbox;
mod snapshot;
mod words;

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::path::{
    Path,
    PathBuf,
};

use serde::Deserialize;

pub use process::{
    COMMAND_TIMEOUT,
    Output,
};
pub use words::split_words;

use sandbox::Sandbox;

/// A corpus file.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Corpus {
    pub cases: Vec<Case>,
}

/// One comparison.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Case {
    pub name: String,
    /// Why grft differs, for a known divergence.
    #[serde(default)]
    pub note: Option<String>,
    /// The object formats to run in, each from a fixture of its own.
    #[serde(default = "every_format")]
    pub formats: Vec<ObjectFormat>,
    /// Builds the fixture, with real git.
    #[serde(default)]
    pub setup: Vec<SetupStep>,
    /// The commands under test, each the arguments after `git`.
    pub run: Commands,
    /// Where the commands run, relative to the work directory (setup runs
    /// in the work directory itself); default: the work directory.
    #[serde(default)]
    pub cwd: Option<String>,
    /// What the commands read on stdin; none, stdin is closed.
    #[serde(default)]
    pub stdin: Option<String>,
    /// Variables set for setup and every command, over the oracle's own.
    /// `{work}` in a value, or in a word of a `setup` or `run` command
    /// line, stands for the work directory's absolute path.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// Variables set only for the commands under test, over `env`: not for
    /// setup, nor for the git that reads the state back. For what would
    /// stop git there (`GIT_CONFIG_PARAMETERS` it cannot parse,
    /// `GIT_TEST_ASSUME_DIFFERENT_OWNER`). `{work}` as in `env`.
    #[serde(default)]
    pub run_env: BTreeMap<String, String>,
    #[serde(default = "every_check")]
    pub checks: Vec<Check>,
    /// The platforms the case runs on, for a setup that needs what only
    /// some have (Unix links and permissions); default: all. Elsewhere it
    /// is skipped with that reason.
    #[serde(default)]
    pub platforms: Option<Vec<Platform>>,
    /// The last command's exit code, checked on both sides.
    #[serde(default)]
    pub expect_status: Option<i32>,
    /// The last command's stdout, checked on both sides.
    #[serde(default)]
    pub expect_stdout: Option<String>,
    /// The last command's stderr, checked on both sides.
    #[serde(default)]
    pub expect_stderr: Option<String>,
}

impl Case {
    const fn pins_a_value(&self) -> bool {
        self.expect_status.is_some() || self.expect_stdout.is_some() || self.expect_stderr.is_some()
    }
}

/// A platform a case can be limited to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Platform {
    Unix,
    Windows,
}

impl Platform {
    /// The platform the oracle runs on.
    const fn current() -> Self {
        if cfg!(windows) {
            Self::Windows
        } else {
            Self::Unix
        }
    }
}

/// The hash a repository's objects are named by.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ObjectFormat {
    Sha1,
    Sha256,
}

impl ObjectFormat {
    /// The name git gives it (`extensions.objectFormat`, `GIT_DEFAULT_HASH`).
    pub const fn name(self) -> &'static str {
        match self {
            Self::Sha1 => "sha1",
            Self::Sha256 => "sha256",
        }
    }
}

impl fmt::Display for ObjectFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

fn every_format() -> Vec<ObjectFormat> {
    vec![ObjectFormat::Sha1, ObjectFormat::Sha256]
}

/// A step building a fixture.
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum SetupStep {
    /// A git command line, the arguments after `git`, split as
    /// [`split_words`] does. It must succeed.
    Git(String),
    /// A file to write in the work directory.
    Write(WriteFile),
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WriteFile {
    /// Its path, relative to the work directory; parents are created.
    pub write: String,
    pub content: String,
}

/// One command line, or several run in order.
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum Commands {
    One(String),
    Many(Vec<String>),
}

impl Commands {
    fn argvs(&self) -> Result<Vec<Vec<String>>, String> {
        match self {
            Self::One(line) => Ok(vec![split_words(line)?]),
            Self::Many(lines) => lines.iter().map(|line| split_words(line)).collect(),
        }
    }
}

/// What is compared after each command.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Check {
    Stdout,
    Stderr,
    Status,
    /// The repository and files the command left, read with real git.
    Repo,
}

impl Check {
    const fn name(self) -> &'static str {
        match self {
            Self::Stdout => "stdout",
            Self::Stderr => "stderr",
            Self::Status => "status",
            Self::Repo => "repo",
        }
    }
}

fn every_check() -> Vec<Check> {
    vec![Check::Stdout, Check::Stderr, Check::Status, Check::Repo]
}

/// Which side a value came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Git,
    Grft,
}

/// How a case went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    Pass,
    /// git and grft disagree. `git` and `grft` are the first lines that
    /// differ, with their line number.
    Diverge {
        format: ObjectFormat,
        check: String,
        git: String,
        grft: String,
    },
    /// A side disagrees with the value the case pins.
    Unexpected {
        format: ObjectFormat,
        check: String,
        side: Side,
        expected: String,
        got: String,
    },
    /// The case is for other platforms than this one.
    SkippedPlatform(Vec<Platform>),
    /// The case cannot run for another reason.
    Skipped(String),
    Error(String),
}

#[derive(Debug, Clone)]
pub struct CaseResult {
    pub name: String,
    pub status: Status,
}

/// Read a corpus file.
pub fn load_corpus(path: &Path) -> Result<Corpus, String> {
    let text = fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    toml::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))
}

/// The corpus directory.
pub fn corpus_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("corpus")
}

/// The file of cases grft does not match yet: run and reported, never
/// failing.
pub const KNOWN_DIVERGENCES: &str = "known_divergences.toml";

/// Every corpus file's name, sorted, [`KNOWN_DIVERGENCES`] included.
pub fn corpus_files() -> Result<Vec<String>, String> {
    let dir = corpus_dir();
    let mut names = Vec::new();
    for entry in fs::read_dir(&dir).map_err(|e| format!("{}: {e}", dir.display()))? {
        let entry = entry.map_err(|e| format!("{}: {e}", dir.display()))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.ends_with(".toml") {
            names.push(name);
        }
    }
    names.sort();
    Ok(names)
}

/// The git to compare against: `$GIT_BIN`, if it runs; `None` when it is
/// unset or does not run. Never just any git on `PATH`: the corpus is
/// measured against one version (CI pins it), and another would differ for
/// its own reasons. A relative `GIT_BIN` is refused, as `PATH` or the
/// directory a command runs in would decide which git it is.
pub fn git_program() -> Result<Option<PathBuf>, String> {
    let Some(program) = absolute_var("GIT_BIN")? else {
        return Ok(None);
    };
    Ok(std::process::Command::new(&program)
        .arg("--version")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|_| program))
}

/// The grft under test: `$GRFT_BIN`, which must be absolute, else the
/// workspace's debug build, which a workspace test run builds for
/// `apps/grft`'s own integration tests.
pub fn grft_program() -> Result<PathBuf, String> {
    Ok(absolute_var("GRFT_BIN")?.unwrap_or_else(|| {
        let exe = format!("grft{}", std::env::consts::EXE_SUFFIX);
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/debug")
            .join(exe)
    }))
}

/// The path in the variable `name`, refused unless it is absolute.
fn absolute_var(name: &str) -> Result<Option<PathBuf>, String> {
    let Some(value) = std::env::var_os(name) else {
        return Ok(None);
    };
    let path = PathBuf::from(value);
    if path.is_absolute() {
        Ok(Some(path))
    } else {
        Err(format!(
            "{name} must be an absolute path, not {}",
            path.display()
        ))
    }
}

/// Run every case of `corpus`: against git and grft when git is given,
/// else grft alone against the values the cases pin.
pub fn run_corpus(corpus: &Corpus, git: Option<&Path>, grft: &Path) -> Vec<CaseResult> {
    corpus
        .cases
        .iter()
        .map(|case| CaseResult {
            name: case.name.clone(),
            status: run_case(case, git, grft),
        })
        .collect()
}

fn run_case(case: &Case, git: Option<&Path>, grft: &Path) -> Status {
    if case.platforms.as_ref().is_some_and(Vec::is_empty) {
        return Status::Error("`platforms` is empty: the case would run nowhere".into());
    }
    if case.formats.is_empty() {
        return Status::Error("`formats` is empty: the case would run nowhere".into());
    }
    if case.checks.is_empty() {
        return Status::Error("`checks` is empty: the case would check nothing".into());
    }
    let argvs = match case.run.argvs() {
        Ok(argvs) => argvs,
        Err(e) => return Status::Error(e),
    };
    if argvs.is_empty() {
        return Status::Error("`run` is empty: the case has no command".into());
    }
    if let Some(platforms) = &case.platforms
        && !platforms.contains(&Platform::current())
    {
        return Status::SkippedPlatform(platforms.clone());
    }
    for &format in &case.formats {
        let status = match git {
            Some(git) => compare_sides(case, &argvs, format, git, grft),
            None => grft_alone(case, &argvs, format, grft),
        }
        .unwrap_or_else(Status::Error);
        if status != Status::Pass {
            return status;
        }
    }
    Status::Pass
}

/// What one side did: each command's output, and the state after it when
/// the case compares the repository.
struct Run {
    outputs: Vec<Output>,
    states: Vec<Option<String>>,
}

fn compare_sides(
    case: &Case,
    argvs: &[Vec<String>],
    format: ObjectFormat,
    git: &Path,
    grft: &Path,
) -> Result<Status, String> {
    let sandbox = Sandbox::new(format, &case.env, Some(git))?;
    setup(&sandbox, case, git)?;
    sandbox.seal()?;
    let git_run = run_side(&sandbox, case, argvs, git, Some(git))?;
    let grft_run = run_side(&sandbox, case, argvs, grft, Some(git))?;

    for (i, argv) in argvs.iter().enumerate() {
        let label = |check: Check| format!("`git {}` {}", argv.join(" "), check.name());
        let (a, b) = (&git_run.outputs[i], &grft_run.outputs[i]);
        for &check in &case.checks {
            let difference = match check {
                Check::Stdout => first_difference(&a.stdout, &b.stdout),
                Check::Stderr => first_difference(&a.stderr, &b.stderr),
                Check::Status => (a.code != b.code).then(|| (a.status_text(), b.status_text())),
                Check::Repo => match (&git_run.states[i], &grft_run.states[i]) {
                    (Some(a), Some(b)) => first_difference(a.as_bytes(), b.as_bytes()),
                    _ => None,
                },
            };
            if let Some((git, grft)) = difference {
                return Ok(Status::Diverge {
                    format,
                    check: label(check),
                    git,
                    grft,
                });
            }
        }
    }
    for (side, run) in [(Side::Git, &git_run), (Side::Grft, &grft_run)] {
        if let Some(status) = judge_pins(case, format, side, run) {
            return Ok(status);
        }
    }
    Ok(Status::Pass)
}

fn grft_alone(
    case: &Case,
    argvs: &[Vec<String>],
    format: ObjectFormat,
    grft: &Path,
) -> Result<Status, String> {
    if !case.setup.is_empty() {
        return Ok(Status::Skipped("its setup needs git (GIT_BIN)".into()));
    }
    if !case.pins_a_value() {
        return Ok(Status::Skipped(
            "pins no value to check grft alone against".into(),
        ));
    }
    let sandbox = Sandbox::new(format, &case.env, None)?;
    sandbox.seal()?;
    let run = run_side(&sandbox, case, argvs, grft, None)?;
    Ok(judge_pins(case, format, Side::Grft, &run).unwrap_or(Status::Pass))
}

/// Build the fixture in the sandbox with real git.
fn setup(sandbox: &Sandbox, case: &Case, git: &Path) -> Result<(), String> {
    for step in &case.setup {
        match step {
            SetupStep::Git(line) => {
                let argv: Vec<String> = split_words(line)?
                    .iter()
                    .map(|word| sandbox.expand(word))
                    .collect();
                let output = process::run(&mut sandbox.command(git, &argv), None)?;
                if output.code != Some(0) {
                    return Err(format!(
                        "setup `git {line}` exited {}: {}",
                        output.status_text(),
                        String::from_utf8_lossy(&output.stderr).trim_end()
                    ));
                }
            }
            SetupStep::Write(file) => {
                let path = sandbox.work().join(&file.write);
                if let Some(parent) = path.parent() {
                    fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
                }
                fs::write(&path, &file.content).map_err(|e| format!("{}: {e}", path.display()))?;
            }
        }
    }
    Ok(())
}

/// Run the case's commands with `program` on a fresh copy of the fixture,
/// reading the state after each with `git` when given and compared.
fn run_side(
    sandbox: &Sandbox,
    case: &Case,
    argvs: &[Vec<String>],
    program: &Path,
    git: Option<&Path>,
) -> Result<Run, String> {
    sandbox.reset()?;
    let snapshot = git.filter(|_| case.checks.contains(&Check::Repo));
    let mut run = Run {
        outputs: Vec::new(),
        states: Vec::new(),
    };
    for argv in argvs {
        let stdin = case.stdin.as_deref().map(str::as_bytes);
        let argv: Vec<String> = argv.iter().map(|word| sandbox.expand(word)).collect();
        let mut command = sandbox.command(program, &argv);
        command.envs(case.run_env.iter().map(|(k, v)| (k, sandbox.expand(v))));
        if let Some(dir) = &case.cwd {
            command.current_dir(sandbox.work().join(dir));
        }
        run.outputs.push(process::run(&mut command, stdin)?);
        run.states.push(
            snapshot
                .map(|git| snapshot::take(sandbox, git))
                .transpose()?,
        );
    }
    Ok(run)
}

/// Check the last command's output against the values the case pins.
fn judge_pins(case: &Case, format: ObjectFormat, side: Side, run: &Run) -> Option<Status> {
    let last = run.outputs.last()?;
    let unexpected = |check: &str, expected: String, got: String| Status::Unexpected {
        format,
        check: check.into(),
        side,
        expected,
        got,
    };
    if let Some(code) = case.expect_status
        && last.code != Some(code)
    {
        return Some(unexpected("status", code.to_string(), last.status_text()));
    }
    for (check, expected, got) in [
        ("stdout", &case.expect_stdout, &last.stdout),
        ("stderr", &case.expect_stderr, &last.stderr),
    ] {
        if let Some(expected) = expected
            && expected.as_bytes() != got.as_slice()
        {
            return Some(unexpected(
                check,
                expected.clone(),
                String::from_utf8_lossy(got).into_owned(),
            ));
        }
    }
    None
}

/// The first line where `a` and `b` differ, each as `line N: text`, escaped
/// so control bytes and a missing final newline show; `None` when they are
/// the same bytes.
fn first_difference(a: &[u8], b: &[u8]) -> Option<(String, String)> {
    if a == b {
        return None;
    }
    let (mut a_lines, mut b_lines) = (lines(a), lines(b));
    let mut number = 1;
    loop {
        match (a_lines.next(), b_lines.next()) {
            (Some(x), Some(y)) if x == y => number += 1,
            (x, y) => return Some((describe(number, x), describe(number, y))),
        }
    }
}

/// `bytes` as lines, each keeping its newline so a missing one differs.
fn lines(bytes: &[u8]) -> impl Iterator<Item = &[u8]> {
    bytes.split_inclusive(|&b| b == b'\n')
}

fn describe(number: usize, line: Option<&[u8]>) -> String {
    line.map_or_else(
        || format!("line {number}: (end of output)"),
        |line| format!("line {number}: {}", line.escape_ascii()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identical_bytes_have_no_difference() {
        assert_eq!(first_difference(b"a\nb\n", b"a\nb\n"), None);
    }

    #[test]
    fn the_first_differing_line_is_named() {
        let (a, b) = first_difference(b"a\nb\nc\n", b"a\nx\nc\n").unwrap();
        assert_eq!(a, r"line 2: b\n");
        assert_eq!(b, r"line 2: x\n");
    }

    #[test]
    fn a_missing_final_newline_differs() {
        let (a, b) = first_difference(b"a\n", b"a").unwrap();
        assert_eq!(a, r"line 1: a\n");
        assert_eq!(b, "line 1: a");
    }

    #[test]
    fn a_shorter_output_ends_first() {
        let (a, b) = first_difference(b"a\n", b"a\nb\n").unwrap();
        assert_eq!(a, "line 2: (end of output)");
        assert_eq!(b, r"line 2: b\n");
    }

    #[test]
    fn a_case_defaults_to_both_formats_and_every_check() {
        let corpus: Corpus = toml::from_str(
            r#"
            [[cases]]
            name = "c"
            setup = ["init -q", { write = "a", content = "x" }]
            run = "status"
            "#,
        )
        .unwrap();
        let case = &corpus.cases[0];
        assert_eq!(case.formats, every_format());
        assert_eq!(case.checks, every_check());
        assert!(matches!(case.setup[1], SetupStep::Write(_)));
        assert_eq!(case.run.argvs().unwrap(), [["status"]]);
    }

    #[test]
    fn a_case_runs_its_commands_in_its_cwd() {
        let corpus: Corpus = toml::from_str(
            r#"
            [[cases]]
            name = "c"
            setup = ["init -q", { write = "a/b/f", content = "" }]
            run = "rev-parse --show-prefix"
            cwd = "a/b"
            "#,
        )
        .unwrap();
        let case = &corpus.cases[0];
        assert_eq!(case.cwd.as_deref(), Some("a/b"));
        // The commands run there: a shell's `mkdir` makes its directory
        // there. (Not its own report of where it is, whose form on Windows
        // was not one a path lookup took.)
        let sandbox = Sandbox::new(ObjectFormat::Sha1, &case.env, None).unwrap();
        fs::create_dir_all(sandbox.work().join("a/b")).unwrap();
        sandbox.seal().unwrap();
        let shell = shell();
        let mut probe = case.clone();
        probe.run = Commands::One(if cfg!(windows) {
            "/c mkdir made".into()
        } else {
            "-c 'mkdir made'".into()
        });
        let run = run_side(&sandbox, &probe, &probe.run.argvs().unwrap(), &shell, None).unwrap();
        assert_eq!(run.outputs[0].code, Some(0), "{:?}", run.outputs[0]);
        assert!(sandbox.work().join("a/b/made").is_dir());
        assert!(!sandbox.work().join("made").exists());
        // Without `cwd`, the work directory.
        probe.cwd = None;
        let run = run_side(&sandbox, &probe, &probe.run.argvs().unwrap(), &shell, None).unwrap();
        assert_eq!(run.outputs[0].code, Some(0), "{:?}", run.outputs[0]);
        assert!(sandbox.work().join("made").is_dir());
        assert!(!sandbox.work().join("a/b/made").exists());
    }

    /// A shell to run probes with: on Windows the one `ComSpec` names (else
    /// `cmd.exe` in `SystemRoot`), which is where Windows has it, not at a
    /// fixed path; elsewhere `/bin/sh`.
    fn shell() -> PathBuf {
        if cfg!(windows) {
            std::env::var_os("ComSpec").map_or_else(
                || {
                    let root = std::env::var_os("SystemRoot").expect("SystemRoot is set");
                    PathBuf::from(root).join("System32").join("cmd.exe")
                },
                PathBuf::from,
            )
        } else {
            PathBuf::from("/bin/sh")
        }
    }

    /// `run_env` reaches the commands under test and not setup: a setup
    /// step failing on it would stop the case.
    #[cfg(unix)]
    #[test]
    fn run_env_is_for_the_commands_under_test_only() {
        let corpus: Corpus = toml::from_str(
            r#"
            [[cases]]
            name = "c"
            run = "-c 'echo $ONLY_RUN'"
            env = { BOTH = "b" }
            run_env = { ONLY_RUN = "{work}/r" }
            "#,
        )
        .unwrap();
        let case = &corpus.cases[0];
        let sandbox = Sandbox::new(ObjectFormat::Sha1, &case.env, None).unwrap();
        let setup_env = sandbox.command(Path::new("/x"), &[]);
        assert!(setup_env.get_envs().all(|(k, _)| k != "ONLY_RUN"));
        sandbox.seal().unwrap();
        let run = run_side(
            &sandbox,
            case,
            &case.run.argvs().unwrap(),
            Path::new("/bin/sh"),
            None,
        )
        .unwrap();
        let got = String::from_utf8(run.outputs[0].stdout.clone()).unwrap();
        assert_eq!(got, format!("{}/r\n", sandbox.work().display()));
    }

    #[test]
    fn work_in_a_variable_is_the_work_directory() {
        let env = BTreeMap::from([("X".to_owned(), "{work}/a:{work}".to_owned())]);
        let sandbox = Sandbox::new(ObjectFormat::Sha1, &env, None).unwrap();
        let work = sandbox.work().display().to_string();
        let command = sandbox.command(Path::new("/x"), &[]);
        let got = command
            .get_envs()
            .find(|(k, _)| *k == "X")
            .and_then(|(_, v)| v)
            .unwrap();
        assert_eq!(got.to_str().unwrap(), format!("{work}/a:{work}"));
    }

    #[test]
    fn a_case_for_other_platforms_is_skipped() {
        let (here, other) = if cfg!(windows) {
            ("windows", "unix")
        } else {
            ("unix", "windows")
        };
        let corpus: Corpus = toml::from_str(&format!(
            r#"
            [[cases]]
            name = "both"
            run = "--version"
            platforms = ["unix", "windows"]

            [[cases]]
            name = "here"
            run = "--version"
            platforms = ["{here}"]

            [[cases]]
            name = "elsewhere"
            run = "--version"
            platforms = ["{other}"]
            "#
        ))
        .unwrap();
        assert_eq!(
            corpus.cases[0].platforms,
            Some(vec![Platform::Unix, Platform::Windows])
        );
        let skipped = |case: &Case| {
            matches!(
                run_case(case, None, Path::new("/nonexistent")),
                Status::SkippedPlatform(_)
            )
        };
        assert!(!skipped(&corpus.cases[0]), "a case for both ran");
        assert!(!skipped(&corpus.cases[1]), "a case for here ran");
        assert!(skipped(&corpus.cases[2]), "a case for elsewhere skipped");
    }

    #[test]
    fn an_unknown_field_is_refused() {
        let parsed: Result<Corpus, _> = toml::from_str(
            r#"
            [[cases]]
            name = "c"
            run = "status"
            expect_stdot = "x"
            "#,
        );
        assert!(parsed.is_err());
    }

    #[test]
    fn empty_run_checks_and_platforms_are_refused() {
        let parse_case = |toml_str: &str| -> Case {
            let corpus: Corpus = toml::from_str(toml_str).unwrap();
            corpus.cases.into_iter().next().unwrap()
        };

        let empty_run = parse_case(
            r#"
            [[cases]]
            name = "empty-run"
            run = []
            expect_status = 0
            "#,
        );
        let empty_checks = parse_case(
            r#"
            [[cases]]
            name = "empty-checks"
            run = "--version"
            checks = []
            "#,
        );
        let empty_platforms = parse_case(
            r#"
            [[cases]]
            name = "empty-platforms"
            run = "--version"
            platforms = []
            "#,
        );
        let empty_formats = parse_case(
            r#"
            [[cases]]
            name = "empty-formats"
            run = "--version"
            formats = []
            "#,
        );

        for (case, expected) in [
            (&empty_run, "`run` is empty"),
            (&empty_checks, "`checks` is empty"),
            (&empty_platforms, "`platforms` is empty"),
            (&empty_formats, "`formats` is empty"),
        ] {
            match run_case(case, None, Path::new("/nonexistent")) {
                Status::Error(msg) => assert!(
                    msg.contains(expected),
                    "{}: expected error containing {expected:?}, got {msg:?}",
                    case.name
                ),
                other => panic!(
                    "{}: expected Status::Error containing {expected:?}, got {other:?}",
                    case.name
                ),
            }
        }
    }
}
