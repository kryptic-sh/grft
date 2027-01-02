//! `git hash-object`: the ID of each file's content as an object, and with
//! `-w` the loose object itself.

mod blobs;
mod config;
mod conversion;
mod input;
mod options;

use std::ffi::OsString;
use std::fs::File;
use std::io::{
    self,
    BufRead,
    BufReader,
    Read,
    Write,
};
use std::path::Path;

use grft_core::hash::{
    ObjectFormat,
    ObjectId,
};
use grft_core::object::{
    ATTRIBUTES_MAX_BYTES,
    CheckError,
    Checked,
    ObjectType,
    check_object,
    hash_object,
    unquote_c_style,
};
use grft_core::odb::{
    Odb,
    WriteError,
    WriteOptions,
    hash_object_from,
};
use grft_core::refs::check_ref_format;
use grft_core::repo::format::FormatError;
use grft_core::repo::settings::check_outside_repository;
use grft_core::repo::{
    self,
    DiscoverError,
    Environment,
    Options,
    Repository,
    path,
};

use self::config::Settings;
use self::conversion::{
    Conversion,
    Guard,
    Guarded,
};
use self::input::Source;
use crate::{
    Context,
    FATAL,
    USAGE,
    fatal_bytes,
    not_implemented,
    objects_dir,
    open_odb,
};

/// The longest line `--stdin-paths` takes; no path the OS opens is longer.
const LINE_MAX_BYTES: u64 = 1 << 20;

pub use self::options::option_names;

/// `git hash-object <args>`.
pub fn run(args: &[OsString], cx: &Context, stdout: &mut dyn Write, stderr: &mut dyn Write) -> u8 {
    let options = match options::parse(args, stderr) {
        Ok(options) => options,
        Err(options::Stop::Help) => {
            options::write_usage(stdout);
            return 0;
        }
        Err(options::Stop::NotImplemented(arg)) => {
            return not_implemented(stderr, Some(&[b"hash-object ", arg].concat()));
        }
        Err(options::Stop::Exit(code)) => return code,
    };
    let repo = match repository(cx, options.write, stderr) {
        Ok(repo) => repo,
        Err(code) => return code,
    };
    let settings = match Settings::load(cx, repo.as_ref(), stderr) {
        Ok(settings) => settings,
        Err(code) => return code,
    };
    if let Some(conflict) = options.conflict() {
        let _ = writeln!(stderr, "error: {conflict}");
        options::write_usage(stderr);
        return USAGE;
    }
    let mut command = match Command::new(cx, &options, repo.as_ref(), &settings, stderr) {
        Ok(command) => command,
        Err(code) => return code,
    };
    match command.run(stdout, stderr) {
        Ok(()) => 0,
        Err(code) => code,
    }
}

/// The repository, if the command runs in one. Without `-w` git goes on
/// where it finds none, or one it will not use.
fn repository(cx: &Context, write: bool, stderr: &mut dyn Write) -> Result<Option<Repository>, u8> {
    let found = crate::setup(cx, write, stderr).map_err(|e| fatal_bytes(stderr, e.as_bytes()))?;
    match found.result {
        Ok(repo) => {
            let _ = stderr.write_all(&repo::report(&found.warnings, None));
            return Ok(Some(repo));
        }
        Err(
            DiscoverError::NotARepository
            | DiscoverError::MountPoint(_)
            | DiscoverError::NotAGitDir(_)
            | DiscoverError::DubiousOwnership { .. }
            | DiscoverError::BareRepositoryNotAllowed(_),
        ) if !write => {}
        // A repository of a newer format is warned about and left alone.
        Err(DiscoverError::Format(
            err @ (FormatError::TooNew(_)
            | FormatError::UnknownExtensions(_)
            | FormatError::V1OnlyInV0(_)),
        )) if !write => {
            let _ = stderr.write_all(&repo::report(&found.warnings, None));
            let _ = stderr.write_all(&repo::report_line("warning", err.to_string().as_bytes()));
        }
        Err(err) => {
            let _ = stderr.write_all(&repo::report(&found.warnings, Some(&err)));
            return Err(FATAL);
        }
    }
    check_config_outside(cx, stderr)?;
    Ok(None)
}

/// With no repository, git still checks the config it does read.
fn check_config_outside(cx: &Context, stderr: &mut dyn Write) -> Result<(), u8> {
    let mut opts =
        Options::from_env(&cx.env).map_err(|e| fatal_bytes(stderr, e.to_string().as_bytes()))?;
    opts.locations =
        grft_core::repo::config::Locations::from_env(&cx.env, cx.system_config.as_deref())
            .map_err(|e| fatal_bytes(stderr, e.to_string().as_bytes()))?;
    let (mut warnings, mut result) = check_outside_repository(&opts);
    if matches!(result, Err(DiscoverError::NoRuntimePrefix(_))) {
        let prefix = grft_core::install::runtime_prefix(&cx.env, stderr)
            .map_err(|e| fatal_bytes(stderr, e.to_string().as_bytes()))?;
        opts.interpolation.runtime_prefix = Some(prefix);
        (warnings, result) = check_outside_repository(&opts);
    }
    let _ = stderr.write_all(&repo::report(&warnings, result.as_ref().err()));
    result.map_err(|_| FATAL)
}

/// What each file is hashed with.
struct Command<'a> {
    env: &'a Environment,
    repo: Option<&'a Repository>,
    options: &'a options::Options<'a>,
    settings: &'a Settings,
    conversion: Conversion<'a>,
    /// Where git runs, which file names are opened from.
    cwd: Vec<u8>,
    /// Where the command started below the top of the work tree.
    prefix: Vec<u8>,
    format: ObjectFormat,
    /// The store and how to write to it, with `-w`.
    store: Option<Store>,
}

struct Store {
    odb: Odb,
    /// The objects directory as git names it in messages.
    display: Vec<u8>,
    options: WriteOptions,
}

impl<'a> Command<'a> {
    fn new(
        cx: &'a Context,
        options: &'a options::Options<'a>,
        repo: Option<&'a Repository>,
        settings: &'a Settings,
        stderr: &mut dyn Write,
    ) -> Result<Self, u8> {
        let cwd = match repo {
            Some(repo) => repo.cwd().to_vec(),
            None => path::from_os(
                cx.env
                    .cwd()
                    .map_err(|e| fatal_bytes(stderr, e.to_string().as_bytes()))?,
            ),
        };
        let store = match repo {
            Some(repo) if options.write => {
                // git also records such an object's other name.
                if repo.compat_object_format().is_some() {
                    return Err(not_implemented(
                        stderr,
                        Some(b"hash-object -w with extensions.compatObjectFormat"),
                    ));
                }
                let dir =
                    objects_dir(repo, &cx.env).map_err(|e| fatal_bytes(stderr, e.as_bytes()))?;
                let odb = open_odb(repo, &cx.env).map_err(|e| fatal_bytes(stderr, e.as_bytes()))?;
                Some(Store {
                    odb,
                    display: dir.display,
                    options: settings.write_options(),
                })
            }
            _ => None,
        };
        Ok(Self {
            env: &cx.env,
            repo,
            options,
            settings,
            conversion: Conversion::new(cx, repo, settings, cwd.clone()),
            cwd,
            prefix: repo
                .and_then(Repository::prefix)
                .unwrap_or_default()
                .to_vec(),
            format: repo.map_or(ObjectFormat::Sha1, Repository::object_format),
            store,
        })
    }

    fn run(&mut self, stdout: &mut dyn Write, stderr: &mut dyn Write) -> Result<(), u8> {
        let options = self.options;
        let path = options.path.map(|path| self.prefixed(path));
        let path = path.as_deref();
        if options.stdin_paths {
            return self.run_stdin_paths(stdout, stderr);
        }
        let files: Vec<Vec<u8>> = options.files.iter().map(|f| self.prefixed(f)).collect();
        let stdin_vpath = path.filter(|_| !options.no_filters);
        // What git would convert by its attributes is refused before
        // anything is printed or written.
        if options.kind == b"blob" {
            let stdin = (options.stdin > 0).then_some(stdin_vpath).flatten();
            let vpaths = files.iter().filter_map(|file| options.vpath(path, file));
            for vpath in stdin.into_iter().chain(vpaths) {
                if let Some(why) = self.conversion.refusal(vpath) {
                    return Err(not_implemented(stderr, Some(why.as_bytes())));
                }
            }
        }
        if options.stdin > 0 {
            let source = input::standard_input();
            let oid = self.hash(source, stdin_vpath, stderr)?;
            print(&oid, stdout, stderr)?;
        }
        for file in &files {
            let oid = self.hash_file(file, options.vpath(path, file), stderr)?;
            print(&oid, stdout, stderr)?;
        }
        Ok(())
    }

    fn run_stdin_paths(
        &mut self,
        stdout: &mut dyn Write,
        stderr: &mut dyn Write,
    ) -> Result<(), u8> {
        let source = input::standard_input()
            .map_err(|e| fatal_bytes(stderr, path::os_error_message(&e).as_bytes()))?;
        let mut lines = BufReader::new(source.file);
        loop {
            let mut line = Vec::new();
            // A read that fails ends the paths, as the end of them does.
            let read = (&mut lines)
                .take(LINE_MAX_BYTES)
                .read_until(b'\n', &mut line)
                .unwrap_or(0);
            if read == 0 {
                return Ok(());
            }
            if line.last() == Some(&b'\n') {
                line.pop();
                if line.last() == Some(&b'\r') {
                    line.pop();
                }
            } else if read as u64 == LINE_MAX_BYTES {
                return Err(not_implemented(
                    stderr,
                    Some(b"hash-object --stdin-paths with a line over 1 MiB"),
                ));
            }
            if line.first() == Some(&b'"') {
                // What follows the closing quote is not looked at.
                let (path, _) = unquote_c_style(&line)
                    .ok_or_else(|| fatal_bytes(stderr, b"line is badly quoted"))?;
                line = path;
            }
            // The OS takes a path up to its first NUL.
            if let Some(nul) = line.iter().position(|&b| b == 0) {
                line.truncate(nul);
            }
            let vpath = (!self.options.no_filters).then_some(line.as_slice());
            let oid = self.hash_file(&line, vpath, stderr)?;
            print(&oid, stdout, stderr)?;
        }
    }

    /// `path` given on the command line, from where git runs.
    fn prefixed(&self, path: &[u8]) -> Vec<u8> {
        if path::is_absolute(path) {
            path.to_vec()
        } else {
            [&self.prefix, path].concat()
        }
    }

    fn hash_file(
        &mut self,
        file: &[u8],
        vpath: Option<&[u8]>,
        stderr: &mut dyn Write,
    ) -> Result<ObjectId, u8> {
        let opened = if file.is_empty() {
            Err(io::Error::from(io::ErrorKind::NotFound))
        } else {
            path::to_os(&path::join(&self.cwd, file)).and_then(File::open)
        };
        match opened {
            Ok(opened) => self.hash(Ok(Source::new(opened)), vpath, stderr),
            Err(err) => {
                let message = [
                    b"could not open '",
                    file,
                    b"' for reading: ",
                    path::os_error_message(&err).as_bytes(),
                ]
                .concat();
                Err(fatal_bytes(stderr, &message))
            }
        }
    }

    /// The ID of what `source` holds, written with `-w`. `vpath` is the
    /// path git converts the content for, if it may.
    fn hash(
        &mut self,
        source: io::Result<Source>,
        vpath: Option<&[u8]>,
        stderr: &mut dyn Write,
    ) -> Result<ObjectId, u8> {
        let options = self.options;
        let Ok(kind) = ObjectType::from_bytes(options.kind) else {
            let message = [b"invalid object type \"", options.kind, b"\""].concat();
            return Err(fatal_bytes(stderr, &message));
        };
        let guard = match vpath {
            Some(vpath) if kind == ObjectType::Blob => {
                if let Some(why) = self.conversion.refusal(vpath) {
                    return Err(not_implemented(stderr, Some(why.as_bytes())));
                }
                Guard::new(self.settings, self.store.is_some())
            }
            _ => Guard::default(),
        };
        let mut source = match source {
            Ok(source) if !source.is_dir => source,
            _ => return Err(self.unable(vpath, stderr)),
        };
        // Whether this is a blob git streams, for its size.
        let mut big = false;
        if let Some(size) = source.size {
            let threshold = self
                .settings
                .big_file_threshold()
                .map_err(|e| fatal_bytes(stderr, e.to_string().as_bytes()))?;
            big = kind == ObjectType::Blob && size > threshold;
            // git streams such a blob into a pack.
            if big && self.store.is_some() {
                return Err(not_implemented(
                    stderr,
                    Some(b"hash-object -w of a file over core.bigFileThreshold"),
                ));
            }
        }
        let checked = kind != ObjectType::Blob && !options.literally;
        // What is only hashed is read in parts. What is written is held, as
        // git holds it, which puts its temporary file where git puts it. A
        // file read past its start is streamed only where git streams it.
        let streamed = !checked && self.store.is_none() && (source.offset == 0 || big);
        match source.size {
            Some(size) if streamed => {
                let mut reader = Guarded::new((&mut source.file).take(size), guard);
                let result = hash_object_from(self.format, kind, size, &mut reader);
                if let Some(why) = reader.refusal() {
                    return Err(not_implemented(stderr, Some(why.as_bytes())));
                }
                // A blob git streams it reads; anything else it maps.
                if !big && source.leave_mapped(size).is_err() {
                    return Err(self.unable(vpath, stderr));
                }
                result.map_err(|e| self.failed(&e, vpath, stderr))
            }
            size => {
                let mut data = Vec::new();
                let read = match size {
                    Some(size) => source.read_regular(size, &mut data),
                    None => source.file.read_to_end(&mut data).map(|_| true),
                };
                match read {
                    Ok(true) => {}
                    Ok(false) => {
                        let named = vpath.unwrap_or(b"<unknown>");
                        let said = [&b"short read while indexing "[..], named].concat();
                        let _ = stderr.write_all(&repo::report_line("error", &said));
                        return Err(self.unable(vpath, stderr));
                    }
                    Err(_) => return Err(self.unable(vpath, stderr)),
                }
                if let Some(why) = guard.refusal(&data) {
                    return Err(not_implemented(stderr, Some(why.as_bytes())));
                }
                if checked {
                    self.check(kind, &data, stderr)?;
                }
                match &self.store {
                    Some(store) => store
                        .odb
                        .write_object(kind, &data, &store.options)
                        .map_err(|e| self.failed(&e, vpath, stderr)),
                    None => hash_object(self.format, kind, &data)
                        .map_err(|e| fatal_bytes(stderr, e.to_string().as_bytes())),
                }
            }
        }
    }

    fn check(&self, kind: ObjectType, data: &[u8], stderr: &mut dyn Write) -> Result<(), u8> {
        let is_refname = |name: &[u8]| check_ref_format(name, false);
        match check_object(self.format, kind, data, &is_refname) {
            Ok(checked) => {
                let said = self.check_blobs(&checked, stderr)?;
                for line in checked.said.iter().chain(&said) {
                    let _ = stderr.write_all(&repo::report_line("error", line));
                }
                Ok(())
            }
            Err(err) => {
                let CheckError::Malformed(lines) = &err;
                for line in lines {
                    let _ = stderr.write_all(&repo::report_line("error", line));
                }
                Err(fatal_bytes(stderr, err.to_string().as_bytes()))
            }
        }
    }

    /// What git says of the blobs a tree's entries name, which it looks up
    /// in the repository.
    fn check_blobs(&self, checked: &Checked, stderr: &mut dyn Write) -> Result<Vec<Vec<u8>>, u8> {
        if checked.modules.is_empty() && checked.attributes.is_empty() {
            return Ok(Vec::new());
        }
        let Some(repo) = self.repo else {
            return Err(not_implemented(
                stderr,
                Some(
                    b"hash-object outside a repository of a tree with a .gitmodules or \
                      .gitattributes entry",
                ),
            ));
        };
        let limit = usize::try_from(ATTRIBUTES_MAX_BYTES).unwrap_or(usize::MAX);
        let odb = open_odb(repo, self.env)
            .map_err(|e| fatal_bytes(stderr, e.as_bytes()))?
            .with_max_object_bytes(limit);
        blobs::check(&odb, self.settings.has_promisor(), checked)
            .map_err(|why| not_implemented(stderr, Some(why.as_bytes())))
    }

    /// git's last word when an object could not be made.
    fn unable(&self, vpath: Option<&[u8]>, stderr: &mut dyn Write) -> u8 {
        let (verb, end): (&[u8], &[u8]) = if self.store.is_some() {
            (b"add", b" to database")
        } else {
            (b"hash", b"")
        };
        let name = vpath.unwrap_or(b"(null)");
        fatal_bytes(stderr, &[b"Unable to ", verb, b" ", name, end].concat())
    }

    /// A file of the store as git names it: below the objects directory as
    /// that is written.
    fn in_objects(&self, file: &Path) -> Vec<u8> {
        let Some(store) = &self.store else {
            return path::from_os(file);
        };
        match file.strip_prefix(store.odb.objects_dir()) {
            Ok(rest) => {
                let rest = path::from_os(rest);
                [&store.display[..], b"/", &rest].concat()
            }
            Err(_) => path::from_os(file),
        }
    }

    fn failed(&self, err: &WriteError, vpath: Option<&[u8]>, stderr: &mut dyn Write) -> u8 {
        let mut error = |message: &[u8]| {
            let _ = stderr.write_all(&repo::report_line("error", message));
        };
        match err {
            WriteError::InsufficientPermission(_) => {
                let display = self.store.as_ref().map_or(&[][..], |s| &s.display);
                error(
                    &[
                        b"insufficient permission for adding an object to repository database ",
                        display,
                    ]
                    .concat(),
                );
            }
            WriteError::CreateTemp(e) => error(
                format!(
                    "unable to create temporary file: {}",
                    path::os_error_message(e)
                )
                .as_bytes(),
            ),
            // git dies on these two where it finds them.
            WriteError::Write(e) => {
                let message = format!(
                    "unable to write loose object file: {}",
                    path::os_error_message(e)
                );
                return fatal_bytes(stderr, message.as_bytes());
            }
            WriteError::Sync { path: file, source } => {
                let said = [
                    &b"fsync error on '"[..],
                    &self.in_objects(file),
                    b"': ",
                    path::os_error_message(source).as_bytes(),
                ]
                .concat();
                return fatal_bytes(stderr, &said);
            }
            WriteError::Publish { path: file, source } => error(
                &[
                    &b"unable to write file "[..],
                    &self.in_objects(file),
                    b": ",
                    path::os_error_message(source).as_bytes(),
                ]
                .concat(),
            ),
            WriteError::SetPermissions { path: file, .. } => error(
                &[
                    &b"unable to set permission to '"[..],
                    &self.in_objects(file),
                    b"'",
                ]
                .concat(),
            ),
            WriteError::Read(_) | WriteError::SizeMismatch { .. } => {}
            // git dies on these where it finds them.
            _ => return fatal_bytes(stderr, err.to_string().as_bytes()),
        }
        self.unable(vpath, stderr)
    }
}

/// One ID on its line, sent on at once, as git does for a reader that waits
/// for each.
fn print(oid: &ObjectId, stdout: &mut dyn Write, stderr: &mut dyn Write) -> Result<(), u8> {
    let Err(err) = writeln!(stdout, "{oid}").and_then(|()| stdout.flush()) else {
        return Ok(());
    };
    // git dies of SIGPIPE, which a shell shows as 128 + 13.
    if err.kind() == io::ErrorKind::BrokenPipe {
        return Err(141);
    }
    let message = format!(
        "write failure on 'hash to stdout': {}",
        path::os_error_message(&err)
    );
    Err(fatal_bytes(stderr, message.as_bytes()))
}
