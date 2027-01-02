//! The config `hash-object` acts on, read where git reads it: setup has
//! checked most values by then, and the rest are looked at only when they
//! are needed.

use std::io::Write;

use grft_core::config::{
    NumberReason,
    ValueError,
    parse_bool,
    parse_uint,
};
use grft_core::odb::{
    SharedRepository,
    SharedRepositoryError,
    WriteOptions,
};
use grft_core::repo::config::{
    ConfigSource,
    KeyResolver,
    Loaded,
    ReadConfig,
    read_config,
};
use grft_core::repo::safe::Interpolation;
use grft_core::repo::{
    self,
    DiscoverError,
    Repository,
    path,
};

use crate::{
    Context,
    FATAL,
    fatal_bytes,
};

/// `core.bigFileThreshold` when unset: 512 MiB.
const DEFAULT_BIG_FILE_THRESHOLD_BYTES: u64 = 512 << 20;

/// zlib's own default level, which -1 asks for.
const ZLIB_DEFAULT_LEVEL: u32 = 6;

/// `core.autocrlf`.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum AutoCrlf {
    False,
    True,
    Input,
}

/// Every entry git reads for this command, by the name it resolves to, in
/// the order read.
pub(super) struct Settings {
    entries: Vec<(Vec<u8>, Loaded)>,
}

impl Settings {
    pub(super) fn load(
        cx: &Context,
        repo: Option<&Repository>,
        stderr: &mut dyn Write,
    ) -> Result<Self, u8> {
        let start_cwd = cx
            .env
            .cwd()
            .map(path::from_os)
            .map_err(|e| fatal_bytes(stderr, e.to_string().as_bytes()))?;
        let mut interpolation = Interpolation::from_env(&cx.env, None);
        // Setup has printed whatever these reads warn about.
        let read = |interpolation: &Interpolation| {
            read_config(
                &ReadConfig {
                    env: &cx.env,
                    repo,
                    start_cwd: &start_cwd,
                    system_config: cx.system_config.as_deref(),
                    source: ConfigSource::Default,
                    includes: true,
                    require_file: false,
                    interpolation,
                },
                &mut Vec::new(),
            )
        };
        let mut result = read(&interpolation);
        if matches!(result, Err(DiscoverError::NoRuntimePrefix(_))) {
            let prefix = grft_core::install::runtime_prefix(&cx.env, stderr)
                .map_err(|e| fatal_bytes(stderr, e.to_string().as_bytes()))?;
            interpolation.runtime_prefix = Some(prefix);
            result = read(&interpolation);
        }
        let loaded = result.map_err(|e| {
            let _ = stderr.write_all(&repo::report(&[], Some(&e)));
            FATAL
        })?;
        let mut keys = KeyResolver::default();
        let entries: Vec<_> = loaded
            .into_iter()
            .map(|item| (keys.resolve(&item.entry), item))
            .collect();
        let settings = Self { entries };
        if let Some(value) = settings.unexpandable_path(&interpolation) {
            let said = [&b"failed to expand user dir in: '"[..], value, b"'"].concat();
            return Err(fatal_bytes(stderr, &said));
        }
        Ok(settings)
    }

    /// The first value of a path that git expands as it reads it, here for
    /// no use of its own, and cannot: a `~` that names no home.
    fn unexpandable_path(&self, interpolation: &Interpolation) -> Option<&[u8]> {
        self.entries
            .iter()
            .filter(|(name, _)| name == b"core.attributesfile" || name == b"core.excludesfile")
            .filter_map(|(_, item)| item.entry.value())
            .map(|value| value.strip_prefix(b":(optional)").unwrap_or(value))
            .find(|value| value.starts_with(b"~") && interpolation.expand(value).is_err())
    }

    fn last(&self, name: &str) -> Option<&Loaded> {
        self.entries
            .iter()
            .rev()
            .find(|(key, _)| key == name.as_bytes())
            .map(|(_, item)| item)
    }

    /// The value of the last `name`, `None` inside for one with no `=`.
    fn value(&self, name: &str) -> Option<Option<&[u8]>> {
        self.last(name).map(|item| item.entry.value())
    }

    pub(super) fn autocrlf(&self) -> AutoCrlf {
        match self.value("core.autocrlf") {
            Some(Some(value)) if value.eq_ignore_ascii_case(b"input") => AutoCrlf::Input,
            Some(value) if parse_bool(value) == Some(true) => AutoCrlf::True,
            _ => AutoCrlf::False,
        }
    }

    /// Whether `core.safecrlf` asks for a word about line ends, as it does
    /// unless set to false.
    pub(super) fn safecrlf(&self) -> bool {
        self.value("core.safecrlf")
            .is_none_or(|value| parse_bool(value) != Some(false))
    }

    pub(super) fn attributes_file(&self) -> Option<&[u8]> {
        self.value("core.attributesfile").flatten()
    }

    /// Whether attributes are to be read from a tree (`attr.tree`).
    pub(super) fn has_attribute_tree(&self) -> bool {
        self.value("attr.tree").is_some()
    }

    /// Whether a filter driver is configured so that git dies when it
    /// converts anything at all.
    pub(super) fn has_broken_filter(&self) -> bool {
        self.entries.iter().any(|(name, item)| {
            let Some(rest) = name.strip_prefix(b"filter.") else {
                return false;
            };
            let value = item.entry.value();
            let command = [&b".clean"[..], b".smudge", b".process"]
                .into_iter()
                .any(|end| rest.ends_with(end));
            (command && value.is_none())
                || (rest.ends_with(b".required") && parse_bool(value).is_none())
        })
    }

    /// Whether a remote may be asked for an object that is not here.
    pub(super) fn has_promisor(&self) -> bool {
        self.entries.iter().any(|(name, item)| {
            name.as_slice() == b"extensions.partialclone"
                || (name.starts_with(b"remote.")
                    && name.ends_with(b".promisor")
                    && parse_bool(item.entry.value()) == Some(true))
        })
    }

    pub(super) fn big_file_threshold(&self) -> Result<u64, ValueError> {
        let Some(item) = self.last("core.bigfilethreshold") else {
            return Ok(DEFAULT_BIG_FILE_THRESHOLD_BYTES);
        };
        let value = item.entry.value();
        value
            .ok_or(NumberReason::InvalidUnit)
            .and_then(parse_uint)
            // git reads it into a C `unsigned long`, 32 bits on Windows.
            .and_then(|n| {
                if cfg!(windows) && u32::try_from(n).is_err() {
                    Err(NumberReason::OutOfRange)
                } else {
                    Ok(n)
                }
            })
            .map_err(|reason| ValueError::Number {
                name: b"core.bigfilethreshold".to_vec(),
                value: value.unwrap_or_default().to_vec(),
                origin: item.entry.origin().clone(),
                reason,
            })
    }

    pub(super) fn write_options(&self) -> WriteOptions {
        let defaults = WriteOptions::default();
        // `core.looseCompression` wins over `core.compression`, whichever
        // is set later.
        let level = self
            .last("core.loosecompression")
            .or_else(|| self.last("core.compression"))
            .and_then(|item| item.entry.int().ok());
        let compression_level = level.map_or(defaults.compression_level, |level| {
            u32::try_from(level).unwrap_or(ZLIB_DEFAULT_LEVEL)
        });
        let fsync = flushes_objects(
            self.value("core.fsync").flatten(),
            self.value("core.fsyncobjectfiles").map(parse_bool),
        );
        WriteOptions {
            compression_level,
            shared: self
                .value("core.sharedrepository")
                .map_or(defaults.shared, shared_repository),
            fsync,
            rename_only: self
                .value("core.createobject")
                .flatten()
                .is_some_and(|v| v.eq_ignore_ascii_case(b"rename")),
        }
    }
}

/// Whether loose objects are flushed to disk: where the `core.fsync` list
/// names them, and where `core.fsyncObjectFiles` is true whatever the list
/// says.
fn flushes_objects(list: Option<&[u8]>, object_files: Option<Option<bool>>) -> bool {
    list.is_some_and(syncs_loose_objects) || object_files == Some(Some(true))
}

/// Whether the `core.fsync` list names loose objects, which the default
/// leaves out: an item names every component it is the start of. A `-` with
/// nothing after it ends the list.
fn syncs_loose_objects(list: &[u8]) -> bool {
    const HOLDING: [&[u8]; 5] = [b"loose-object", b"objects", b"committed", b"added", b"all"];
    list.split(|&b| b == b',')
        .map(<[u8]>::trim_ascii_start)
        .take_while(|&item| item != b"-")
        .any(|item| !item.is_empty() && HOLDING.iter().any(|name| name.starts_with(item)))
}

/// A number as `strtol` reads all of it in base 8, if it is one.
fn octal(value: &[u8]) -> Option<i32> {
    let text = std::str::from_utf8(value).ok()?;
    if text.is_empty() {
        return Some(0);
    }
    i32::from_str_radix(text.trim_ascii_start(), 8).ok()
}

/// `core.sharedRepository`'s value: a word, an octal mode, or a boolean.
fn shared_repository(value: Option<&[u8]>) -> SharedRepository {
    match value {
        Some(b"umask") => return SharedRepository::Umask,
        Some(b"group") => return SharedRepository::Group,
        Some(b"all" | b"world" | b"everybody") => return SharedRepository::Everybody,
        _ => {}
    }
    let refused = SharedRepository::Refused;
    match value.and_then(octal) {
        Some(0) => SharedRepository::Umask,
        Some(1) => SharedRepository::Group,
        Some(2) => SharedRepository::Everybody,
        Some(mode) => {
            let mode = mode.cast_unsigned();
            if mode & 0o600 == 0o600 {
                SharedRepository::Mode(mode & 0o666)
            } else {
                refused(SharedRepositoryError::OwnerShutOut(mode))
            }
        }
        None => match parse_bool(value) {
            Some(true) => SharedRepository::Group,
            Some(false) => SharedRepository::Umask,
            None => refused(SharedRepositoryError::NotBoolean(
                value.unwrap_or_default().to_vec(),
            )),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What git 2.56.1 did with each value (`-c
    /// core.sharedRepository=...`).
    #[test]
    fn shared_repository_values() {
        use SharedRepository::{
            Everybody,
            Group,
            Mode,
            Umask,
        };
        for (value, expected) in [
            (&b"umask"[..], Umask),
            (b"", Umask),
            (b"0", Umask),
            (b"off", Umask),
            (b"group", Group),
            (b"1", Group),
            (b" 1", Group),
            (b"1k", Group),
            (b"9", Group),
            (b"yes", Group),
            (b"all", Everybody),
            (b"+2", Everybody),
            (b"640", Mode(0o640)),
            (b"7777", Mode(0o666)),
            (b"-1", Mode(0o666)),
        ] {
            assert_eq!(shared_repository(Some(value)), expected, "{value:?}");
        }
        assert_eq!(shared_repository(None), Group);
        for (value, expected) in [
            (&b"3"[..], SharedRepositoryError::OwnerShutOut(3)),
            (b"0400", SharedRepositoryError::OwnerShutOut(0o400)),
            (
                b"GROUP",
                SharedRepositoryError::NotBoolean(b"GROUP".to_vec()),
            ),
        ] {
            assert_eq!(
                shared_repository(Some(value)),
                SharedRepository::Refused(expected),
                "{value:?}"
            );
        }
    }

    #[test]
    fn fsync_lists_that_name_loose_objects() {
        for list in ["loose-object", "all", "pack,objects", " added", "-all,comm"] {
            assert!(syncs_loose_objects(list.as_bytes()), "{list}");
        }
        for list in ["", "none", "pack", "-loose-object", "index,reference"] {
            assert!(!syncs_loose_objects(list.as_bytes()), "{list}");
        }
    }

    #[test]
    fn either_setting_has_objects_flushed() {
        let on = Some(Some(true));
        for (list, object_files, expected) in [
            (None, None, false),
            (None, on, true),
            (Some("none"), on, true),
            (Some("-loose-object"), on, true),
            (Some("loose-object"), Some(Some(false)), true),
            (Some("pack"), None, false),
            (Some("-,loose-object"), None, false),
        ] {
            assert_eq!(
                flushes_objects(list.map(str::as_bytes), object_files),
                expected,
                "{list:?} {object_files:?}"
            );
        }
    }
}
