//! Every committed seed and regression input through its target, on
//! stable, so a crash a fuzzer found stays fixed without a fuzzer.

use std::collections::BTreeSet;
use std::path::Path;

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

/// The names in `dir` (file stems with `extension`, or directories when it
/// is `None`), empty when `dir` does not exist.
fn names(dir: &str, extension: Option<&str>) -> BTreeSet<String> {
    let Ok(entries) = std::fs::read_dir(root().join(dir)) else {
        return BTreeSet::new();
    };
    entries
        .map(|entry| entry.unwrap().path())
        .filter(|path| match extension {
            Some(ext) => path.extension().is_some_and(|e| e == ext),
            None => path.is_dir(),
        })
        .map(|path| path.file_stem().unwrap().to_string_lossy().into_owned())
        .collect()
}

fn target_names() -> BTreeSet<String> {
    grft_fuzz::TARGETS
        .iter()
        .map(|(name, _)| (*name).to_owned())
        .collect()
}

#[test]
fn every_seed_and_regression_input_passes_its_target() {
    let mut ran = 0;
    for (name, target) in grft_fuzz::TARGETS {
        for dir in ["seeds", "regressions"] {
            let Ok(entries) = std::fs::read_dir(root().join(dir).join(name)) else {
                continue;
            };
            for entry in entries {
                let path = entry.unwrap().path();
                let data = std::fs::read(&path).unwrap();
                eprintln!("{}", path.display());
                target(&data);
                ran += 1;
            }
        }
    }
    // Every target has seeds, so a run that found none read the wrong place.
    assert!(ran >= grft_fuzz::TARGETS.len(), "ran {ran} inputs");
}

#[test]
fn targets_binaries_and_input_dirs_match() {
    let targets = target_names();
    // Each target has a binary and each binary a target, so none is fuzzed
    // without being replayed or the other way round.
    assert_eq!(names("fuzz_targets", Some("rs")), targets, "fuzz_targets/");
    for name in &targets {
        let seeds = std::fs::read_dir(root().join("seeds").join(name)).map_or(0, Iterator::count);
        assert!(seeds > 0, "{name} has no seeds");
    }
    // An input under a directory no target is named after would be skipped
    // without a word.
    for dir in ["seeds", "regressions"] {
        let unknown: Vec<_> = names(dir, None).difference(&targets).cloned().collect();
        assert!(unknown.is_empty(), "{dir}/ for no target: {unknown:?}");
    }
}
