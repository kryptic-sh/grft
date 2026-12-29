//! Command-line argument parsing for `git config`.

use std::ffi::OsString;
use std::io::Write;
use std::mem::discriminant;

use crate::{
    USAGE,
    fatal_bytes,
};

use super::usage::write_action_usage;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SourceFlag<'a> {
    Global,
    System,
    Local,
    Worktree,
    File(&'a [u8]),
    Blob(&'a [u8]),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ActionFlag {
    Get,
    GetAll,
    List,
}

impl ActionFlag {
    const fn flag_name(self) -> &'static str {
        match self {
            Self::Get => "--get",
            Self::GetAll => "--get-all",
            Self::List => "--list",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ValueType {
    Bool,
    Int,
    BoolOrInt,
    Path,
    Color,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Subcommand {
    None,
    List,
    Get,
}

pub(super) struct Options<'a> {
    pub(super) subcommand: Subcommand,
    pub(super) source: Option<SourceFlag<'a>>,
    pub(super) action: Option<ActionFlag>,
    pub(super) value_type: Option<ValueType>,
    pub(super) null: bool,
    pub(super) name_only: bool,
    pub(super) show_origin: bool,
    pub(super) show_scope: bool,
    pub(super) includes: Option<bool>,
    pub(super) default: Option<&'a [u8]>,
    pub(super) positional: Vec<&'a [u8]>,
}

impl Default for Options<'_> {
    fn default() -> Self {
        Self {
            subcommand: Subcommand::None,
            source: None,
            action: None,
            value_type: None,
            null: false,
            name_only: false,
            show_origin: false,
            show_scope: false,
            includes: None,
            default: None,
            positional: Vec::new(),
        }
    }
}

pub(super) enum ParseOutcome<'a> {
    Run(Options<'a>),
    FullHelp,
    SubcommandHelp(Subcommand),
    NotImplemented(Vec<u8>),
    Exit(u8),
}

pub(super) enum ResolvedAction<'a> {
    List,
    Get(&'a [u8]),
    GetAll(&'a [u8]),
}

pub(super) fn resolve_action<'a>(
    opts: &Options<'a>,
    stderr: &mut dyn Write,
) -> Result<ResolvedAction<'a>, ParseOutcome<'a>> {
    let action = opts.action.or(match opts.subcommand {
        Subcommand::List => Some(ActionFlag::List),
        Subcommand::Get => Some(ActionFlag::Get),
        Subcommand::None => None,
    });
    match action {
        Some(ActionFlag::List) => {
            if !opts.positional.is_empty() {
                let _ = stderr.write_all(b"error: wrong number of arguments, should be 0\n");
                return Err(ParseOutcome::Exit(USAGE));
            }
            Ok(ResolvedAction::List)
        }
        Some(flag @ (ActionFlag::Get | ActionFlag::GetAll)) => match opts.positional.as_slice() {
            [key] => Ok(match flag {
                ActionFlag::Get => ResolvedAction::Get(key),
                ActionFlag::GetAll => ResolvedAction::GetAll(key),
                ActionFlag::List => unreachable!(),
            }),
            [_, _] => Err(ParseOutcome::NotImplemented(
                b"config <value-pattern>".to_vec(),
            )),
            _ => {
                let msg = if opts.subcommand == Subcommand::Get {
                    b"error: wrong number of arguments, should be 1\n".as_slice()
                } else {
                    b"error: wrong number of arguments, should be from 1 to 2\n".as_slice()
                };
                let _ = stderr.write_all(msg);
                Err(ParseOutcome::Exit(USAGE))
            }
        },
        None => match opts.positional.as_slice() {
            [] => {
                let _ = stderr.write_all(b"error: no action specified\n");
                Err(ParseOutcome::Exit(USAGE))
            }
            [key] => Ok(ResolvedAction::Get(key)),
            [_, _] => Err(ParseOutcome::NotImplemented(
                b"config <name> <value>".to_vec(),
            )),
            _ => {
                let _ =
                    stderr.write_all(b"error: wrong number of arguments, should be from 1 to 2\n");
                Err(ParseOutcome::Exit(USAGE))
            }
        },
    }
}

pub(super) fn parse_args<'a>(args: &'a [OsString], stderr: &mut dyn Write) -> ParseOutcome<'a> {
    let mut opts = Options::default();
    let mut idx = 0usize;
    if let Some(first) = args.first().map(|a| a.as_encoded_bytes()) {
        match first {
            b"list" => {
                opts.subcommand = Subcommand::List;
                idx = 1;
            }
            b"get" => {
                opts.subcommand = Subcommand::Get;
                idx = 1;
            }
            b"set" | b"unset" | b"rename-section" | b"remove-section" | b"edit" => {
                return ParseOutcome::NotImplemented(first.to_vec());
            }
            _ => {}
        }
    }

    let mut after_double_dash = false;
    while let Some(raw) = args.get(idx) {
        let arg = raw.as_encoded_bytes();
        if after_double_dash {
            opts.positional.push(arg);
            idx += 1;
            continue;
        }
        if arg == b"--" || arg == b"--end-of-options" {
            after_double_dash = true;
            idx += 1;
            continue;
        }
        if arg == b"-" || !arg.starts_with(b"-") {
            // `git config` stops parsing options at the first non-option arg.
            after_double_dash = true;
            opts.positional.push(arg);
            idx += 1;
            continue;
        }

        if let Some(name) = arg.strip_prefix(b"--") {
            match parse_long_opt(name, arg, args, &mut idx, &mut opts, stderr) {
                Ok(None) => {}
                Ok(Some(outcome)) => return outcome,
                Err(code) => return ParseOutcome::Exit(code),
            }
            idx += 1;
            continue;
        }

        match parse_short_opts(&arg[1..], args, &mut idx, &mut opts, stderr) {
            Ok(None) => {}
            Ok(Some(outcome)) => return outcome,
            Err(code) => return ParseOutcome::Exit(code),
        }
        idx += 1;
    }

    ParseOutcome::Run(opts)
}

fn set_source<'a>(
    opts: &mut Options<'a>,
    src: SourceFlag<'a>,
    stderr: &mut dyn Write,
) -> Result<(), u8> {
    if let Some(prev) = opts.source
        && discriminant(&prev) != discriminant(&src)
    {
        let _ = stderr.write_all(b"error: only one config file at a time\n");
        return Err(USAGE);
    }
    opts.source = Some(src);
    Ok(())
}

fn set_action(opts: &mut Options<'_>, act: ActionFlag, stderr: &mut dyn Write) -> Result<(), u8> {
    if let Some(prev) = opts.action
        && prev != act
    {
        let _ = writeln!(
            stderr,
            "error: options '{}' and '{}' cannot be used together",
            act.flag_name(),
            prev.flag_name()
        );
        return Err(USAGE);
    }
    opts.action = Some(act);
    Ok(())
}

fn set_type(opts: &mut Options<'_>, vt: ValueType, stderr: &mut dyn Write) -> Result<(), u8> {
    if let Some(prev) = opts.value_type
        && prev != vt
    {
        let _ = stderr.write_all(b"error: only one type at a time\n");
        return Err(USAGE);
    }
    opts.value_type = Some(vt);
    Ok(())
}

fn parse_type_arg<'a>(
    val: &'a [u8],
    opts: &mut Options<'a>,
    stderr: &mut dyn Write,
) -> Result<Option<ParseOutcome<'a>>, u8> {
    match val {
        b"bool" => set_type(opts, ValueType::Bool, stderr)?,
        b"int" => set_type(opts, ValueType::Int, stderr)?,
        b"bool-or-int" => set_type(opts, ValueType::BoolOrInt, stderr)?,
        b"path" => set_type(opts, ValueType::Path, stderr)?,
        b"color" => set_type(opts, ValueType::Color, stderr)?,
        b"bool-or-str" | b"expiry-date" => {
            return Ok(Some(ParseOutcome::NotImplemented(
                [b"--type=", val].concat(),
            )));
        }
        other => {
            let msg = [b"unrecognized --type argument, ", other].concat();
            return Err(fatal_bytes(stderr, &msg));
        }
    }
    Ok(None)
}

fn take_long_val<'a>(
    name: &[u8],
    args: &'a [OsString],
    idx: &mut usize,
    stderr: &mut dyn Write,
) -> Result<&'a [u8], u8> {
    if let Some(next) = args.get(*idx + 1) {
        *idx += 1;
        Ok(next.as_encoded_bytes())
    } else {
        let _ = stderr.write_all(b"error: option `");
        let _ = stderr.write_all(name);
        let _ = stderr.write_all(b"' requires a value\n");
        Err(USAGE)
    }
}

fn parse_long_opt<'a>(
    name: &'a [u8],
    raw: &'a [u8],
    args: &'a [OsString],
    idx: &mut usize,
    opts: &mut Options<'a>,
    stderr: &mut dyn Write,
) -> Result<Option<ParseOutcome<'a>>, u8> {
    let sub = opts.subcommand;
    if let Some(val) = name.strip_prefix(b"file=") {
        set_source(opts, SourceFlag::File(val), stderr)?;
        return Ok(None);
    }
    if let Some(val) = name.strip_prefix(b"blob=") {
        set_source(opts, SourceFlag::Blob(val), stderr)?;
        return Ok(None);
    }
    if let Some(val) = name.strip_prefix(b"type=") {
        return parse_type_arg(val, opts, stderr);
    }
    if let Some(val) = name.strip_prefix(b"default=") {
        opts.default = Some(val);
        return Ok(None);
    }
    if name.starts_with(b"value=") || name.starts_with(b"url=") || name.starts_with(b"comment=") {
        return Ok(Some(ParseOutcome::NotImplemented(raw.to_vec())));
    }

    match name {
        b"help" | b"help-all" => {
            return Ok(Some(if sub == Subcommand::None {
                ParseOutcome::FullHelp
            } else {
                ParseOutcome::SubcommandHelp(sub)
            }));
        }
        b"global" => set_source(opts, SourceFlag::Global, stderr)?,
        b"no-global" => {
            if matches!(opts.source, Some(SourceFlag::Global)) {
                opts.source = None;
            }
        }
        b"system" => set_source(opts, SourceFlag::System, stderr)?,
        b"no-system" => {
            if matches!(opts.source, Some(SourceFlag::System)) {
                opts.source = None;
            }
        }
        b"local" => set_source(opts, SourceFlag::Local, stderr)?,
        b"no-local" => {
            if matches!(opts.source, Some(SourceFlag::Local)) {
                opts.source = None;
            }
        }
        b"worktree" => set_source(opts, SourceFlag::Worktree, stderr)?,
        b"no-worktree" => {
            if matches!(opts.source, Some(SourceFlag::Worktree)) {
                opts.source = None;
            }
        }
        b"file" => {
            let val = take_long_val(b"file", args, idx, stderr)?;
            set_source(opts, SourceFlag::File(val), stderr)?;
        }
        b"no-file" => {
            if matches!(opts.source, Some(SourceFlag::File(_))) {
                opts.source = None;
            }
        }
        b"blob" => {
            let val = take_long_val(b"blob", args, idx, stderr)?;
            set_source(opts, SourceFlag::Blob(val), stderr)?;
        }
        b"no-blob" => {
            if matches!(opts.source, Some(SourceFlag::Blob(_))) {
                opts.source = None;
            }
        }
        b"get" if sub == Subcommand::None => set_action(opts, ActionFlag::Get, stderr)?,
        b"get-all" if sub == Subcommand::None => set_action(opts, ActionFlag::GetAll, stderr)?,
        b"all" if sub == Subcommand::Get => set_action(opts, ActionFlag::GetAll, stderr)?,
        b"no-all" if sub == Subcommand::Get => set_action(opts, ActionFlag::Get, stderr)?,
        b"list" if sub == Subcommand::None => set_action(opts, ActionFlag::List, stderr)?,
        b"null" => opts.null = true,
        b"no-null" => opts.null = false,
        b"name-only" => opts.name_only = true,
        b"no-name-only" => opts.name_only = false,
        b"show-origin" => opts.show_origin = true,
        b"no-show-origin" => opts.show_origin = false,
        b"show-scope" => opts.show_scope = true,
        b"no-show-scope" => opts.show_scope = false,
        b"includes" => opts.includes = Some(true),
        b"no-includes" => opts.includes = Some(false),
        b"type" => {
            let val = take_long_val(b"type", args, idx, stderr)?;
            return parse_type_arg(val, opts, stderr);
        }
        b"no-type" => opts.value_type = None,
        b"bool" => set_type(opts, ValueType::Bool, stderr)?,
        b"int" => set_type(opts, ValueType::Int, stderr)?,
        b"bool-or-int" => set_type(opts, ValueType::BoolOrInt, stderr)?,
        b"path" => set_type(opts, ValueType::Path, stderr)?,
        b"default" => {
            let val = take_long_val(b"default", args, idx, stderr)?;
            opts.default = Some(val);
        }
        b"no-default" => opts.default = None,
        b"get-regexp" | b"get-urlmatch" | b"get-color" | b"get-colorbool" | b"set" | b"add"
        | b"unset" | b"unset-all" | b"replace-all" | b"rename-section" | b"remove-section"
        | b"edit" | b"value" | b"fixed-value" | b"no-fixed-value" | b"url" | b"comment"
        | b"show-names" | b"no-show-names" | b"bool-or-str" | b"expiry-date" | b"regexp"
        | b"no-regexp" => {
            return Ok(Some(ParseOutcome::NotImplemented(raw.to_vec())));
        }
        _ => {
            let _ = stderr.write_all(b"error: unknown option `");
            let _ = stderr.write_all(name);
            let _ = stderr.write_all(b"'\n");
            write_action_usage(sub, stderr);
            return Err(USAGE);
        }
    }
    Ok(None)
}

fn parse_short_opts<'a>(
    switches: &'a [u8],
    args: &'a [OsString],
    idx: &mut usize,
    opts: &mut Options<'a>,
    stderr: &mut dyn Write,
) -> Result<Option<ParseOutcome<'a>>, u8> {
    let sub = opts.subcommand;
    for (pos, &ch) in switches.iter().enumerate() {
        match ch {
            b'h' => {
                return Ok(Some(if sub == Subcommand::None {
                    ParseOutcome::FullHelp
                } else {
                    ParseOutcome::SubcommandHelp(sub)
                }));
            }
            b'l' if sub == Subcommand::None => set_action(opts, ActionFlag::List, stderr)?,
            b'z' => opts.null = true,
            b'e' if sub == Subcommand::None => {
                return Ok(Some(ParseOutcome::NotImplemented(vec![b'-', ch])));
            }
            b'f' => {
                let val = take_short_val(b'f', &switches[pos + 1..], args, idx, stderr)?;
                set_source(opts, SourceFlag::File(val), stderr)?;
                break;
            }
            b't' => {
                let val = take_short_val(b't', &switches[pos + 1..], args, idx, stderr)?;
                return parse_type_arg(val, opts, stderr);
            }
            other => {
                let _ = stderr.write_all(b"error: unknown switch `");
                let _ = stderr.write_all(&[other]);
                let _ = stderr.write_all(b"'\n");
                write_action_usage(sub, stderr);
                return Err(USAGE);
            }
        }
    }
    Ok(None)
}

fn take_short_val<'a>(
    ch: u8,
    rest: &'a [u8],
    args: &'a [OsString],
    idx: &mut usize,
    stderr: &mut dyn Write,
) -> Result<&'a [u8], u8> {
    if !rest.is_empty() {
        return Ok(rest);
    }
    if let Some(next) = args.get(*idx + 1) {
        *idx += 1;
        Ok(next.as_encoded_bytes())
    } else {
        let _ = stderr.write_all(b"error: switch `");
        let _ = stderr.write_all(&[ch]);
        let _ = stderr.write_all(b"' requires a value\n");
        Err(USAGE)
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn non_utf8_unknown_option_and_switch_preserve_raw_bytes() {
        use std::os::unix::ffi::OsStringExt;

        let mut err = Vec::new();
        let opt = [OsString::from_vec(b"--\xffbad".to_vec())];
        assert!(matches!(
            parse_args(&opt, &mut err),
            ParseOutcome::Exit(USAGE)
        ));
        assert!(err.starts_with(b"error: unknown option `\xffbad'\nusage: git config "));

        let mut err = Vec::new();
        let sw = [OsString::from_vec(b"-\xfe".to_vec())];
        assert!(matches!(
            parse_args(&sw, &mut err),
            ParseOutcome::Exit(USAGE)
        ));
        assert!(err.starts_with(b"error: unknown switch `\xfe'\nusage: git config "));
    }
}
