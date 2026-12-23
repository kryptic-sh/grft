# Config error messages are not byte-exact

2026-11-28

Error messages are built as UTF-8 (`from_utf8_lossy`), so bytes that are not
valid UTF-8 in a config value, name or path print as U+FFFD where git prints the
raw bytes. Valid UTF-8 prints as in git. The rest of git's sanitising (control
characters as `?`) is matched.

The library's errors and the CLI need a byte-exact way to write these messages.
