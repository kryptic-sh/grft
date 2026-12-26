//! How much of git's command line the corpus shows grft matching.
//!
//! The commands are git's own list (`git --list-cmds`), with the category
//! git files each under. A command counts as matched when a case in a corpus
//! file (not a known divergence) runs it, and as tried when only a known
//! divergence does. Long options come from what each builtin reports for
//! shell completion (`--git-completion-helper-all`), which leaves out short
//! options and the revision and diff options a command takes through
//! git's shared parsers, so the option counts are a floor, not the whole.

use std::collections::{
    BTreeMap,
    BTreeSet,
};
use std::fmt::Write as _;
use std::path::Path;

use crate::sandbox::Sandbox;
use crate::{
    Corpus,
    KNOWN_DIVERGENCES,
    ObjectFormat,
    corpus_dir,
    corpus_files,
    load_corpus,
    process,
};

/// git's command categories (`command-list.txt`), in the order its own
/// documentation lists them.
const CATEGORIES: [&str; 9] = [
    "mainporcelain",
    "ancillarymanipulators",
    "ancillaryinterrogators",
    "foreignscminterface",
    "plumbingmanipulators",
    "plumbinginterrogators",
    "synchingrepositories",
    "synchelpers",
    "purehelpers",
];

/// What the corpus says about one command.
#[derive(Debug, Default)]
pub struct Command {
    pub category: Option<&'static str>,
    /// Its long options, for a builtin.
    pub options: BTreeSet<String>,
    /// Long options a matched case passes.
    pub matched_options: BTreeSet<String>,
    pub matched_cases: usize,
    pub divergent_cases: usize,
}

impl Command {
    /// Count a case that runs this command with `args`: in a corpus file
    /// when `matched`, else in the known divergences.
    fn count(&mut self, args: &[String], matched: bool) {
        if !matched {
            self.divergent_cases += 1;
            return;
        }
        self.matched_cases += 1;
        for option in args.iter().filter_map(|word| option_name(word)) {
            if self.options.contains(option) {
                self.matched_options.insert(option.to_owned());
            }
        }
    }
}

/// Every git command by name.
pub struct Inventory {
    pub commands: BTreeMap<String, Command>,
    /// Builtins whose completion helper failed, so their options are not
    /// counted.
    pub unlisted: Vec<String>,
}

/// Build the inventory from `git` and the corpus.
pub fn build(git: &Path) -> Result<Inventory, String> {
    let sandbox = Sandbox::new(ObjectFormat::Sha1, &BTreeMap::new(), Some(git))?;
    let list = |what: &str| -> Result<Vec<String>, String> {
        let out = process::run(
            &mut sandbox.command(git, &[format!("--list-cmds={what}")]),
            None,
        )?;
        if out.code != Some(0) {
            return Err(format!(
                "git --list-cmds={what} exited {}",
                out.status_text()
            ));
        }
        Ok(String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(str::to_owned)
            .collect())
    };

    // Builtins that need a repository refuse even to list their options
    // outside one.
    let init = process::run(
        &mut sandbox.command(git, &["init".to_owned(), "-q".to_owned()]),
        None,
    )?;
    if init.code != Some(0) {
        return Err(format!("git init exited {}", init.status_text()));
    }

    let mut commands: BTreeMap<String, Command> = list("main")?
        .into_iter()
        .map(|name| (name, Command::default()))
        .collect();
    for category in CATEGORIES {
        for name in list(&format!("list-{category}"))? {
            if let Some(command) = commands.get_mut(&name) {
                command.category = Some(category);
            }
        }
    }
    let mut unlisted = Vec::new();
    for name in list("builtins")? {
        let Some(command) = commands.get_mut(&name) else {
            continue;
        };
        let args = [name.clone(), "--git-completion-helper-all".to_owned()];
        let out = process::run(&mut sandbox.command(git, &args), None)?;
        if out.code == Some(0) {
            command.options = long_options(&String::from_utf8_lossy(&out.stdout));
        } else {
            unlisted.push(name);
        }
    }

    for file in corpus_files()? {
        let corpus: Corpus = load_corpus(&corpus_dir().join(&file))?;
        let matched = file != KNOWN_DIVERGENCES;
        for case in &corpus.cases {
            for argv in case.run.argvs()? {
                let Some(command) = argv.first().and_then(|name| commands.get_mut(name)) else {
                    continue;
                };
                command.count(&argv[1..], matched);
            }
        }
    }
    Ok(Inventory { commands, unlisted })
}

/// The long option names in completion output: `--path=` is `--path`, and
/// the bare `--` that separates the negated forms is not an option.
fn long_options(helper: &str) -> BTreeSet<String> {
    helper
        .split_whitespace()
        .filter_map(|word| option_name(word).map(str::to_owned))
        .collect()
}

/// The option a command-line word names, `--format=%H` naming `--format`.
fn option_name(word: &str) -> Option<&str> {
    let name = word.split_once('=').map_or(word, |(name, _)| name);
    (name.starts_with("--") && name.len() > 2).then_some(name)
}

impl Inventory {
    /// The inventory as a Markdown report: totals, then one row per command.
    pub fn render(&self) -> String {
        let commands = self.commands.len();
        let matched = self
            .commands
            .values()
            .filter(|c| c.matched_cases > 0)
            .count();
        let tried = self
            .commands
            .values()
            .filter(|c| c.matched_cases == 0 && c.divergent_cases > 0)
            .count();
        let options: usize = self.commands.values().map(|c| c.options.len()).sum();
        let matched_options: usize = self
            .commands
            .values()
            .map(|c| c.matched_options.len())
            .sum();

        let mut out = String::new();
        let mut put = |args: std::fmt::Arguments<'_>| {
            out.write_fmt(args)
                .expect("writing to a String does not fail");
        };
        put(format_args!("# git command inventory\n\n"));
        put(format_args!(
            "- Commands matched by the corpus: {matched} of {commands}\n"
        ));
        put(format_args!(
            "- Commands only in known divergences: {tried}\n"
        ));
        put(format_args!(
            "- Long options matched: {matched_options} of {options} (from shell \
             completion: short, revision and diff options are not listed)\n\n"
        ));
        if !self.unlisted.is_empty() {
            put(format_args!(
                "- Builtins whose options could not be listed: {}\n\n",
                self.unlisted.join(", ")
            ));
        }
        put(format_args!(
            "| Command | Category | Matched cases | Divergent cases | Long options matched |\n"
        ));
        put(format_args!("| --- | --- | --- | --- | --- |\n"));
        for (name, c) in &self.commands {
            put(format_args!(
                "| {name} | {} | {} | {} | {} |\n",
                c.category.unwrap_or("-"),
                c.matched_cases,
                c.divergent_cases,
                if c.options.is_empty() {
                    "-".to_owned()
                } else {
                    format!("{} of {}", c.matched_options.len(), c.options.len())
                },
            ));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Command,
        long_options,
        option_name,
    };

    #[test]
    fn an_option_is_named_without_its_value() {
        assert_eq!(option_name("--format=%H"), Some("--format"));
        assert_eq!(option_name("--batch"), Some("--batch"));
        assert_eq!(option_name("-p"), None);
        assert_eq!(option_name("--"), None);
        assert_eq!(option_name("HEAD"), None);
    }

    #[test]
    fn completion_output_lists_long_options() {
        let options = long_options(" --batch --path= -- --no-batch\n");
        assert_eq!(
            options.into_iter().collect::<Vec<_>>(),
            ["--batch", "--no-batch", "--path"]
        );
    }

    #[test]
    fn a_matched_case_counts_the_listed_options_it_passes() {
        let mut command = Command {
            options: long_options("--batch --path= --unordered"),
            ..Command::default()
        };
        let args = |words: &[&str]| words.iter().map(|&w| w.to_owned()).collect::<Vec<_>>();
        command.count(&args(&["--batch", "--path=x", "--unlisted", "-p"]), true);
        command.count(&args(&["--unordered"]), false);
        assert_eq!(command.matched_cases, 1);
        assert_eq!(command.divergent_cases, 1);
        assert_eq!(
            command.matched_options.into_iter().collect::<Vec<_>>(),
            ["--batch", "--path"]
        );
    }
}
