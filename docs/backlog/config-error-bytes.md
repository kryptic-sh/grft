# Some error messages are not byte-exact

2026-11-28

Error messages are built as UTF-8 (`from_utf8_lossy`), so bytes that are not
valid UTF-8 in a config value, name or path print as U+FFFD where git prints the
raw bytes. Valid UTF-8 prints as in git. The rest of git's sanitising (control
characters as `?`) is matched.

The same holds for `fatal: bad shallow line: <line>`: `ShallowError::BadLine`
keeps the line's bytes, and its `Display`, which the commands write, does not.

A `-` among short options (`cat-file -p-foo`) gets `unknown option` and what
follows it in git. grft says so in `hash-object`; its other commands, each with
its own copy of that parsing, say ``unknown switch `-'``.

The library's errors and the CLI need a byte-exact way to write these messages.
