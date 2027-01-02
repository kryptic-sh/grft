//! `git config` (read-only): `--get`, `--get-all`, `--list`, value types,
//! scope/origin display, `--includes`, and `--file` / `--blob` sources.

mod parse;
#[cfg(test)]
mod tests;
mod usage;

use std::ffi::OsString;
use std::io::{
    self,
    Read,
    Write,
};

use grft_core::config::{
    self as grft_config,
    Entry,
    Origin,
    parse_color,
    parse_key,
};
use grft_core::object::{
    ObjectType,
    quote_path_c_style,
};
use grft_core::repo::config::{
    ConfigSource,
    KeyResolver,
    Loaded,
    ReadConfig,
    Scope,
    read_config,
    vars as config_vars,
};
use grft_core::repo::safe::{
    Interpolation,
    path_exists,
};
use grft_core::repo::{
    self,
    DiscoverError,
    Repository,
    path,
    report_line,
};
use grft_core::revision::resolve_single_with_cwd;

use self::parse::{
    Options,
    ParseOutcome,
    ResolvedAction,
    SourceFlag,
    Subcommand,
    ValueType,
    parse_args,
    resolve_action,
};
use self::usage::{
    write_get_usage,
    write_list_usage,
    write_synopsis,
    write_usage,
};
use crate::{
    Context,
    FATAL,
    USAGE,
    fatal_bytes,
    not_implemented,
    open_odb,
    ref_store,
};

/// Options answered by this module, for [`crate::command_names`].
pub fn option_names() -> impl Iterator<Item = &'static str> {
    [
        "--global",
        "--system",
        "--local",
        "--worktree",
        "-f",
        "--file",
        "--blob",
        "--get",
        "--get-all",
        "-l",
        "--list",
        "-z",
        "--null",
        "--name-only",
        "--show-origin",
        "--show-scope",
        "-t",
        "--type",
        "--no-type",
        "--bool",
        "--int",
        "--bool-or-int",
        "--path",
        "--default",
        "--includes",
        "--no-includes",
    ]
    .into_iter()
}

struct EvalContext<'a> {
    cx: &'a Context,
    opts: &'a Options<'a>,
    cwd: &'a [u8],
    interpolation: Interpolation,
}

/// `git config <args>`.
pub fn run(args: &[OsString], cx: &Context, stdout: &mut dyn Write, stderr: &mut dyn Write) -> u8 {
    if args.len() == 1 && args[0].as_encoded_bytes() == b"-h" {
        write_synopsis(stdout);
        return 0;
    }

    let repo = match setup_gently(cx, stderr) {
        Ok(repo) => repo,
        Err(code) => return code,
    };

    let opts = match parse_args(args, stderr) {
        ParseOutcome::Run(opts) => opts,
        ParseOutcome::FullHelp => {
            write_usage(stdout);
            return 0;
        }
        ParseOutcome::SubcommandHelp(sub) => {
            match sub {
                Subcommand::List => write_list_usage(stdout),
                Subcommand::Get => write_get_usage(stdout),
                Subcommand::None => write_usage(stdout),
            }
            return 0;
        }
        ParseOutcome::NotImplemented(arg) => {
            let what = [b"config ", arg.as_slice()].concat();
            return not_implemented(stderr, Some(&what));
        }
        ParseOutcome::Exit(code) => return code,
    };

    let action = match resolve_action(&opts, stderr) {
        Ok(action) => action,
        Err(ParseOutcome::NotImplemented(what)) => {
            return not_implemented(stderr, Some(&what));
        }
        Err(ParseOutcome::Exit(code)) => return code,
        Err(_) => return USAGE,
    };

    if opts.name_only && !matches!(action, ResolvedAction::List) {
        let _ =
            stderr.write_all(b"error: --name-only is only applicable to --list or --get-regexp\n");
        return USAGE;
    }
    if opts.default.is_some() && !matches!(action, ResolvedAction::Get(_)) {
        let _ = stderr.write_all(b"error: --default is only applicable to --get\n");
        return USAGE;
    }

    let includes = opts.includes.unwrap_or_else(|| opts.source.is_none());
    let require_file = matches!(action, ResolvedAction::List);
    let mut stdin_buf = Vec::new();
    let blob_buf: Vec<u8>;
    let source = match opts.source {
        None => ConfigSource::Default,
        Some(SourceFlag::System) => ConfigSource::System,
        Some(SourceFlag::Global) => ConfigSource::Global,
        Some(SourceFlag::Local) => {
            if repo.is_none() {
                return fatal_bytes(stderr, b"--local can only be used inside a git repository");
            }
            ConfigSource::Local
        }
        Some(SourceFlag::Worktree) => {
            if repo.is_none() {
                return fatal_bytes(
                    stderr,
                    b"--worktree can only be used inside a git repository",
                );
            }
            ConfigSource::Worktree
        }
        Some(SourceFlag::File(b"-")) => {
            if let Err(err) = io::stdin().read_to_end(&mut stdin_buf) {
                return fatal_bytes(stderr, err.to_string().as_bytes());
            }
            ConfigSource::Stdin(&stdin_buf)
        }
        Some(SourceFlag::File(path)) => ConfigSource::File(path),
        Some(SourceFlag::Blob(rev)) => {
            let Some(repo) = repo.as_ref() else {
                return fatal_bytes(stderr, b"--blob can only be used inside a git repository");
            };
            match read_blob(repo, &cx.env, rev, stderr) {
                Ok(data) => {
                    blob_buf = data;
                    ConfigSource::Blob {
                        name: rev,
                        data: &blob_buf,
                    }
                }
                Err(code) => return code,
            }
        }
    };

    let system_config = match resolve_system_config(opts.source, cx, stderr) {
        Ok(sys) => sys,
        Err(code) => return code,
    };

    let start_cwd = match cx.env.cwd() {
        Ok(cwd) => path::from_os(cwd),
        Err(err) => {
            let msg = format!(
                "Unable to read current working directory: {}",
                path::os_error_message(err)
            );
            return fatal_bytes(stderr, msg.as_bytes());
        }
    };
    let mut interpolation = Interpolation::from_env(&cx.env, None);
    let entries = match load_entries(
        cx,
        repo.as_ref(),
        &start_cwd,
        system_config.as_deref(),
        source,
        includes,
        require_file,
        &mut interpolation,
        stderr,
    ) {
        Ok(entries) => entries,
        Err(code) => return code,
    };

    let format_cwd = repo.as_ref().map_or(start_cwd.as_slice(), Repository::cwd);
    let mut eval = EvalContext {
        cx,
        opts: &opts,
        cwd: format_cwd,
        interpolation,
    };
    match action {
        ResolvedAction::List => run_list(&entries, &mut eval, stdout, stderr),
        ResolvedAction::Get(key) => run_get(&entries, key, false, &mut eval, stdout, stderr),
        ResolvedAction::GetAll(key) => run_get(&entries, key, true, &mut eval, stdout, stderr),
    }
}

/// Resolve the default system config path when `--system` is passed under
/// `GIT_CONFIG_NOSYSTEM=1` (so `read_early_config` skipped asking git) and
/// `GIT_CONFIG_SYSTEM` is unset.
fn resolve_system_config(
    source: Option<SourceFlag<'_>>,
    cx: &Context,
    stderr: &mut dyn Write,
) -> Result<Option<Vec<u8>>, u8> {
    if source != Some(SourceFlag::System)
        || cx.system_config.is_some()
        || cx.env.var(config_vars::GIT_CONFIG_SYSTEM).is_some()
    {
        return Ok(cx.system_config.clone());
    }
    grft_core::install::system_config(&cx.env, stderr)
        .map(|found| found.or_else(|| repo::config::PLATFORM_SYSTEM_CONFIG.map(<[u8]>::to_vec)))
        .map_err(|err| {
            if err.already_reported() {
                FATAL
            } else {
                fatal_bytes(stderr, err.to_string().as_bytes())
            }
        })
}

fn setup_gently(cx: &Context, stderr: &mut dyn Write) -> Result<Option<Repository>, u8> {
    let found = match crate::setup(cx, false, stderr) {
        Ok(found) => found,
        Err(e) => return Err(fatal_bytes(stderr, e.as_bytes())),
    };
    match found.result {
        Ok(repo) => {
            let _ = stderr.write_all(&repo::report(&found.warnings, None));
            Ok(Some(repo))
        }
        Err(
            DiscoverError::NotARepository
            | DiscoverError::MountPoint(_)
            | DiscoverError::NotAGitDir(_)
            | DiscoverError::DubiousOwnership { .. }
            | DiscoverError::BareRepositoryNotAllowed(_),
        ) => Ok(None),
        Err(err) => {
            let _ = stderr.write_all(&repo::report(&found.warnings, Some(&err)));
            Err(FATAL)
        }
    }
}

fn read_blob(
    repo: &Repository,
    env: &crate::Environment,
    rev: &[u8],
    stderr: &mut dyn Write,
) -> Result<Vec<u8>, u8> {
    let store = match ref_store(repo) {
        Ok(store) => store,
        Err(msg) => return Err(fatal_bytes(stderr, msg.as_bytes())),
    };
    let odb = match open_odb(repo, env) {
        Ok(odb) => odb,
        Err(msg) => return Err(fatal_bytes(stderr, msg.as_bytes())),
    };
    let blob_err = |stderr: &mut dyn Write, msg: &[u8]| {
        let _ = stderr.write_all(&report_line("error", msg));
        fatal_bytes(stderr, b"error processing config file(s)")
    };
    let unresolved = &[b"unable to resolve config blob '", rev, b"'"].concat();
    let Ok(res) = resolve_single_with_cwd(&odb, &store, repo.prefix(), rev) else {
        return Err(blob_err(stderr, unresolved));
    };
    if res.ref_ambiguous {
        let _ = stderr.write_all(&report_line(
            "warning",
            &[b"refname '", rev, b"' is ambiguous."].concat(),
        ));
    }
    let Ok(obj) = odb.read_object(&res.oid) else {
        return Err(blob_err(stderr, unresolved));
    };
    if obj.kind != ObjectType::Blob {
        return Err(blob_err(
            stderr,
            &[b"reference '", rev, b"' does not point to a blob"].concat(),
        ));
    }
    Ok(obj.data)
}

#[expect(
    clippy::too_many_arguments,
    reason = "bridges read_config options and NoRuntimePrefix retry"
)]
fn load_entries(
    cx: &Context,
    repo: Option<&Repository>,
    start_cwd: &[u8],
    system_config: Option<&[u8]>,
    source: ConfigSource<'_>,
    includes: bool,
    require_file: bool,
    interpolation: &mut Interpolation,
    stderr: &mut dyn Write,
) -> Result<Vec<Loaded>, u8> {
    let mut warnings = Vec::new();
    let mut result = read_config(
        &ReadConfig {
            env: &cx.env,
            repo,
            start_cwd,
            system_config,
            source,
            includes,
            require_file,
            interpolation,
        },
        &mut warnings,
    );
    if matches!(result, Err(DiscoverError::NoRuntimePrefix(_))) {
        let prefix = match grft_core::install::runtime_prefix(&cx.env, stderr) {
            Ok(prefix) => prefix,
            Err(err) => return Err(fatal_bytes(stderr, err.to_string().as_bytes())),
        };
        interpolation.runtime_prefix = Some(prefix);
        warnings.clear();
        result = read_config(
            &ReadConfig {
                env: &cx.env,
                repo,
                start_cwd,
                system_config,
                source,
                includes,
                require_file,
                interpolation,
            },
            &mut warnings,
        );
    }
    match result {
        Ok(entries) => {
            let _ = stderr.write_all(&repo::report(&warnings, None));
            Ok(entries)
        }
        Err(err) if matches!(source, ConfigSource::Blob { .. }) => {
            let _ = stderr.write_all(&repo::report(&warnings, None));
            for line in err.errors() {
                let _ = stderr.write_all(&report_line("error", line.as_bytes()));
            }
            let _ = stderr.write_all(&report_line("error", err.to_string().as_bytes()));
            Err(fatal_bytes(stderr, b"error processing config file(s)"))
        }
        Err(err) => {
            let _ = stderr.write_all(&repo::report(&warnings, Some(&err)));
            Err(FATAL)
        }
    }
}

fn run_list(
    entries: &[Loaded],
    eval: &mut EvalContext<'_>,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> u8 {
    for item in entries {
        let name = item.entry.name();
        let formatted = match eval.opts.value_type {
            None => Some(item.entry.value().map(<[u8]>::to_vec)),
            Some(ValueType::Path) => {
                match expand_path_entry(&item.entry, &name, eval, stderr, true) {
                    Ok(Some(v)) => Some(Some(v)),
                    Ok(None) => None,
                    Err(code) => return code,
                }
            }
            Some(vt) => format_typed_non_path(&item.entry, &name, vt, true, stderr)
                .ok()
                .flatten()
                .map(Some),
        };
        let Some(value) = formatted else {
            continue;
        };
        write_prefix(item.scope, item.entry.origin(), eval.opts, stdout);
        let _ = stdout.write_all(&name);
        if !eval.opts.name_only
            && let Some(value) = value
        {
            let _ = stdout.write_all(if eval.opts.null { b"\n" } else { b"=" });
            let _ = stdout.write_all(&value);
        }
        let _ = stdout.write_all(if eval.opts.null { b"\0" } else { b"\n" });
    }
    0
}

fn run_get(
    entries: &[Loaded],
    raw_key: &[u8],
    all: bool,
    eval: &mut EvalContext<'_>,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> u8 {
    let key = match parse_key(raw_key) {
        Ok(key) => key,
        Err(err) => {
            let _ = stderr.write_all(&report_line("error", err.to_string().as_bytes()));
            return 1;
        }
    };

    let mut keys = KeyResolver::default();
    let mut matches: Vec<(Scope, &Origin, Vec<u8>)> = Vec::new();
    for item in entries {
        let resolved = keys.resolve(&item.entry);
        if resolved != key {
            continue;
        }
        let formatted = match eval.opts.value_type {
            None => Some(item.entry.value().unwrap_or_default().to_vec()),
            Some(ValueType::Path) => {
                match expand_path_entry(&item.entry, &key, eval, stderr, false) {
                    Ok(val) => val,
                    Err(code) => return code,
                }
            }
            Some(vt) => match format_typed_non_path(&item.entry, &key, vt, false, stderr) {
                Ok(val) => val,
                Err(code) => return code,
            },
        };
        if let Some(value) = formatted {
            matches.push((item.scope, item.entry.origin(), value));
        }
    }

    if matches.is_empty() {
        let Some(default_val) = eval.opts.default else {
            return 1;
        };
        let formatted = match format_default(&key, default_val, eval, stderr) {
            Ok(Some(v)) => v,
            Ok(None) => return 1,
            Err(code) => return code,
        };
        let origin = Origin::CommandLine(None);
        write_prefix(Scope::Command, &origin, eval.opts, stdout);
        let _ = stdout.write_all(&formatted);
        let _ = stdout.write_all(if eval.opts.null { b"\0" } else { b"\n" });
        return 0;
    }

    if all {
        for (scope, origin, value) in matches {
            write_prefix(scope, origin, eval.opts, stdout);
            let _ = stdout.write_all(&value);
            let _ = stdout.write_all(if eval.opts.null { b"\0" } else { b"\n" });
        }
    } else if let Some((scope, origin, value)) = matches.pop() {
        write_prefix(scope, origin, eval.opts, stdout);
        let _ = stdout.write_all(&value);
        let _ = stdout.write_all(if eval.opts.null { b"\0" } else { b"\n" });
    }
    0
}

fn format_default(
    key: &[u8],
    raw: &[u8],
    eval: &mut EvalContext<'_>,
    stderr: &mut dyn Write,
) -> Result<Option<Vec<u8>>, u8> {
    let Some(vt) = eval.opts.value_type else {
        return Ok(Some(raw.to_vec()));
    };
    let origin = Origin::CommandLine(None);
    match vt {
        ValueType::Bool => match grft_config::parse_bool(Some(raw)) {
            Some(b) => Ok(Some(if b { b"true".as_slice() } else { b"false" }.to_vec())),
            None => Err(fatal_bytes(
                stderr,
                &grft_config::ValueError::Bool {
                    name: key.to_vec(),
                    value: raw.to_vec(),
                }
                .to_string()
                .into_bytes(),
            )),
        },
        ValueType::Int => match grft_config::parse_int(raw) {
            Ok(n) => Ok(Some(n.to_string().into_bytes())),
            Err(reason) => Err(fatal_bytes(
                stderr,
                &grft_config::ValueError::Number {
                    name: key.to_vec(),
                    value: raw.to_vec(),
                    origin,
                    reason,
                }
                .to_string()
                .into_bytes(),
            )),
        },
        ValueType::BoolOrInt => match grft_config::parse_bool_or_int(Some(raw)) {
            Ok(v) => Ok(Some(v.to_string().into_bytes())),
            Err(reason) => Err(fatal_bytes(
                stderr,
                &grft_config::ValueError::Number {
                    name: key.to_vec(),
                    value: raw.to_vec(),
                    origin,
                    reason,
                }
                .to_string()
                .into_bytes(),
            )),
        },
        ValueType::Color => match parse_color(raw) {
            Ok(sgr) => Ok(Some(sgr.into_bytes())),
            Err(err) => {
                let _ = stderr.write_all(&report_line("error", err.to_string().as_bytes()));
                Err(fatal_bytes(stderr, b"unable to parse command-line config"))
            }
        },
        ValueType::Path => expand_path_bytes(raw, eval, stderr),
    }
}

fn format_typed_non_path(
    entry: &Entry,
    name: &[u8],
    vt: ValueType,
    lenient: bool,
    stderr: &mut dyn Write,
) -> Result<Option<Vec<u8>>, u8> {
    match vt {
        ValueType::Bool => match entry.bool() {
            Ok(b) => Ok(Some(if b { b"true".as_slice() } else { b"false" }.to_vec())),
            Err(_) if lenient => Ok(None),
            Err(err) => Err(fatal_bytes(
                stderr,
                &rename_value_error(err, name).into_bytes(),
            )),
        },
        ValueType::Int => match entry.int64() {
            Ok(n) => Ok(Some(n.to_string().into_bytes())),
            Err(_) if lenient => Ok(None),
            Err(err) => Err(fatal_bytes(
                stderr,
                &rename_value_error(err, name).into_bytes(),
            )),
        },
        ValueType::BoolOrInt => match entry.bool_or_int() {
            Ok(v) => Ok(Some(v.to_string().into_bytes())),
            Err(_) if lenient => Ok(None),
            Err(err) => Err(fatal_bytes(
                stderr,
                &rename_value_error(err, name).into_bytes(),
            )),
        },
        ValueType::Color => {
            let Some(val) = entry.value() else {
                let msg = [b"missing value for '", name, b"'"].concat();
                let _ = stderr.write_all(&report_line("error", &msg));
                if lenient {
                    return Ok(None);
                }
                return Err(report_entry_fatal(entry, stderr));
            };
            match parse_color(val) {
                Ok(sgr) => Ok(Some(sgr.into_bytes())),
                Err(_) if lenient => Ok(None),
                Err(err) => {
                    let _ = stderr.write_all(&report_line("error", err.to_string().as_bytes()));
                    Err(report_entry_fatal(entry, stderr))
                }
            }
        }
        ValueType::Path => unreachable!(),
    }
}

fn expand_path_entry(
    entry: &Entry,
    name: &[u8],
    eval: &mut EvalContext<'_>,
    stderr: &mut dyn Write,
    lenient_missing: bool,
) -> Result<Option<Vec<u8>>, u8> {
    let Some(val) = entry.value() else {
        let msg = [b"missing value for '", name, b"'"].concat();
        let _ = stderr.write_all(&report_line("error", &msg));
        if lenient_missing {
            return Ok(None);
        }
        return Err(report_entry_fatal(entry, stderr));
    };
    expand_path_bytes(val, eval, stderr)
}

fn expand_path_bytes(
    val: &[u8],
    eval: &mut EvalContext<'_>,
    stderr: &mut dyn Write,
) -> Result<Option<Vec<u8>>, u8> {
    let (optional, rest) = match val.strip_prefix(b":(optional)") {
        Some(rest) => (true, rest),
        None => (false, val),
    };
    let expanded = match eval.interpolation.expand(rest) {
        Ok(expanded) => expanded,
        Err(DiscoverError::NoRuntimePrefix(_)) => {
            let prefix = match grft_core::install::runtime_prefix(&eval.cx.env, stderr) {
                Ok(prefix) => prefix,
                Err(err) => return Err(fatal_bytes(stderr, err.to_string().as_bytes())),
            };
            eval.interpolation.runtime_prefix = Some(prefix);
            match eval.interpolation.expand(rest) {
                Ok(expanded) => expanded,
                Err(err) => return Err(fatal_bytes(stderr, err.to_string().as_bytes())),
            }
        }
        Err(err) => return Err(fatal_bytes(stderr, err.to_string().as_bytes())),
    };
    if optional && !path_exists(eval.cwd, &expanded) {
        return Ok(None);
    }
    Ok(Some(expanded))
}

fn rename_value_error(err: grft_config::ValueError, name: &[u8]) -> String {
    match err {
        grft_config::ValueError::Bool { value, .. } => grft_config::ValueError::Bool {
            name: name.to_vec(),
            value,
        }
        .to_string(),
        grft_config::ValueError::Number {
            value,
            origin,
            reason,
            ..
        } => grft_config::ValueError::Number {
            name: name.to_vec(),
            value,
            origin,
            reason,
        }
        .to_string(),
        other => other.to_string(),
    }
}

fn report_entry_fatal(entry: &Entry, stderr: &mut dyn Write) -> u8 {
    match entry.origin() {
        Origin::CommandLine(_) => fatal_bytes(stderr, b"unable to parse command-line config"),
        Origin::Blob(name) => {
            let prefix = format!("bad config line {} in blob ", entry.line());
            let msg = [prefix.as_bytes(), name].concat();
            let _ = stderr.write_all(&report_line("error", &msg));
            fatal_bytes(stderr, b"error processing config file(s)")
        }
        Origin::File(p) => {
            let prefix = format!("bad config line {} in file ", entry.line());
            // The name as it was opened: on Windows git keeps its backslashes.
            let msg = [prefix.as_bytes(), p.as_os_str().as_encoded_bytes()].concat();
            fatal_bytes(stderr, &msg)
        }
        other => {
            let msg = format!("bad config line {}{}", entry.line(), other.phrase());
            fatal_bytes(stderr, msg.as_bytes())
        }
    }
}

fn write_prefix(scope: Scope, origin: &Origin, opts: &Options<'_>, stdout: &mut dyn Write) {
    let sep = if opts.null { b"\0" } else { b"\t" };
    if opts.show_scope {
        let _ = stdout.write_all(scope.as_str().as_bytes());
        let _ = stdout.write_all(sep);
    }
    if opts.show_origin {
        let (kind, name): (&[u8], &[u8]) = match origin {
            // The name as it was opened: on Windows git keeps its backslashes.
            Origin::File(p) => (b"file", p.as_os_str().as_encoded_bytes()),
            Origin::Stdin => (b"standard input", b""),
            Origin::Blob(name) => (b"blob", name),
            Origin::SubmoduleBlob(name) => (b"submodule-blob", name),
            Origin::CommandLine(_) => (b"command line", b""),
            Origin::Other(name) => (name, b""),
            _ => (b"", b""),
        };
        let _ = stdout.write_all(kind);
        let _ = stdout.write_all(b":");
        // git quotes the name whatever core.quotePath says, but not with -z.
        let _ = if opts.null {
            stdout.write_all(name)
        } else {
            quote_path_c_style(name, true, stdout)
        };
        let _ = stdout.write_all(sep);
    }
}
