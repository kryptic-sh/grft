//! The corpus through the oracle. Every case must match git (and the values
//! it pins), or skip where it cannot run. With `ORACLE_REQUIRE_GIT` set, as
//! CI sets it, a missing git fails instead of skipping.

use std::path::{
    Path,
    PathBuf,
};

use grft_compat_oracle::{
    CaseResult,
    KNOWN_DIVERGENCES,
    Status,
    corpus_dir,
    corpus_files,
    git_program,
    grft_program,
    load_corpus,
    run_corpus,
};

fn git() -> Option<PathBuf> {
    let git = git_program().unwrap_or_else(|e| panic!("{e}"));
    assert!(
        git.is_some() || std::env::var_os("ORACLE_REQUIRE_GIT").is_none(),
        "ORACLE_REQUIRE_GIT is set but GIT_BIN does not name a git that runs"
    );
    git
}

fn grft() -> PathBuf {
    let grft = grft_program().unwrap_or_else(|e| panic!("{e}"));
    assert!(
        grft.is_file(),
        "no grft at {}: build it (cargo build -p grft) or set GRFT_BIN",
        grft.display()
    );
    grft
}

fn run(file: &str, git: Option<&Path>, grft: &Path) -> Vec<CaseResult> {
    let corpus = load_corpus(&corpus_dir().join(file)).unwrap();
    let results = run_corpus(&corpus, git, grft);
    for r in &results {
        eprintln!("{file}: {}: {:?}", r.name, r.status);
    }
    results
}

fn failures(results: &[CaseResult]) -> Vec<&CaseResult> {
    results
        .iter()
        .filter(|r| {
            !matches!(
                r.status,
                Status::Pass | Status::Skipped(_) | Status::SkippedPlatform(_)
            )
        })
        .collect()
}

/// Every corpus file but the known divergences matches git.
#[test]
fn the_corpus_matches_git() {
    let files: Vec<_> = corpus_files()
        .unwrap()
        .into_iter()
        .filter(|f| f != KNOWN_DIVERGENCES)
        .collect();
    if files.is_empty() {
        eprintln!("no corpus file matches git yet; see {KNOWN_DIVERGENCES}");
        return;
    }
    let (git, grft) = (git(), grft());
    let mut failed = Vec::new();
    let mut skipped = Vec::new();
    let mut passed = 0;
    let mut other_platform = Vec::new();
    for file in &files {
        let results = run(file, git.as_deref(), &grft);
        passed += results.iter().filter(|r| r.status == Status::Pass).count();
        for r in &results {
            match &r.status {
                Status::Skipped(why) => skipped.push(format!("{file}: {}: {why}", r.name)),
                Status::SkippedPlatform(platforms) => {
                    other_platform.push(format!("{file}: {}: only on {platforms:?}", r.name));
                }
                _ => {}
            }
        }
        failed.extend(failures(&results).into_iter().cloned());
    }
    assert!(failed.is_empty(), "{failed:#?}");
    // A skip is not a pass: say what was skipped, and with git on hand
    // only a platform may be the reason (without it, the cases that need
    // git skip).
    eprintln!(
        "{passed} passed, {} for other platforms, {} skipped:",
        other_platform.len(),
        skipped.len()
    );
    for line in &other_platform {
        eprintln!("  other platform: {line}");
    }
    for line in &skipped {
        eprintln!("  skipped {line}");
    }
    assert!(passed > 0, "no case ran");
    if git.is_some() {
        assert!(skipped.is_empty(), "skipped with git: {skipped:#?}");
    }
}

/// Differences not fixed yet: reported, never failing.
#[test]
fn known_divergences_report() {
    let results = run(KNOWN_DIVERGENCES, git().as_deref(), &grft());
    assert!(!results.is_empty(), "{KNOWN_DIVERGENCES} has no cases");
    for r in results {
        if r.status == Status::Pass {
            eprintln!(
                "known divergence {} now matches git: move it to a corpus file",
                r.name
            );
        }
    }
}

/// git compared with itself matches on every case, divergences included:
/// the oracle reports no difference that is not grft's (an environment
/// that leaks in, a fixture the sides do not share, output that is not
/// deterministic).
#[test]
fn git_matches_itself() {
    let Some(git) = git() else {
        eprintln!("skipped: GIT_BIN is not set");
        return;
    };
    let mut passed = 0;
    let mut failed = Vec::new();
    for file in corpus_files().unwrap() {
        let results = run(&file, Some(&git), &git);
        passed += results.iter().filter(|r| r.status == Status::Pass).count();
        failed.extend(failures(&results).into_iter().cloned());
    }
    assert!(failed.is_empty(), "{failed:#?}");
    assert!(passed > 0, "no case ran");
}

/// The git CI compares against is the release grft targets (on Windows, a
/// Git for Windows build of it), so the corpus
/// and `grft_core::GIT_VERSION` cannot drift apart unnoticed. Checked only
/// with `ORACLE_REQUIRE_GIT`, as CI sets it: a local git may be another
/// release.
#[test]
fn the_required_git_is_the_targeted_release() {
    if std::env::var_os("ORACLE_REQUIRE_GIT").is_none() {
        eprintln!("skipped: ORACLE_REQUIRE_GIT is not set");
        return;
    }
    let git = git().expect("ORACLE_REQUIRE_GIT is set");
    let out = std::process::Command::new(git)
        .arg("--version")
        .output()
        .unwrap();
    let line = String::from_utf8(out.stdout).unwrap();
    let rest = line
        .strip_prefix(&format!("git version {}", grft_core::GIT_VERSION))
        .unwrap_or_else(|| panic!("not git {}: {line:?}", grft_core::GIT_VERSION));
    // Git for Windows numbers its builds of a release: `2.56.1.windows.1`.
    let windows_build = rest
        .strip_prefix(".windows.")
        .and_then(|n| n.strip_suffix('\n'))
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
    assert!(
        rest == "\n" || cfg!(windows) && windows_build,
        "not git {}: {line:?}",
        grft_core::GIT_VERSION
    );
}
