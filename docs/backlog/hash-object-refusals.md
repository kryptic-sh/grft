# `hash-object` refuses some of what git does

2027-01-02

Each of these is refused as not implemented, before anything is printed or
written for it.

- A file git may convert: grft has no line-end, `ident`, `working-tree-encoding`
  or `filter` conversion. It refuses a blob with a path wherever an attributes
  file that applies to the path names one of those attributes (or is a link,
  whose warning is not built), `attr.tree` or `GIT_ATTR_SOURCE` is set, a
  `filter.*` setting is one git refuses, or `core.autocrlf` would change CRLF
  line ends or warn under `core.safecrlf`. This lasts until the conversions are
  built, which `add` needs.
- `-w` of a file over `core.bigFileThreshold`: git writes a pack, which is the
  write path's [pack slice](../plan/write-path.md).
- `-w` with `extensions.compatObjectFormat`.
- Some trees with a `.gitmodules` or `.gitattributes` entry that is no link,
  whose blobs git looks up and reports on: any of them outside a repository; a
  `.gitmodules` URL that is not of a plain form (git's URL rules are not built);
  a `.gitmodules` over 100 MiB; two or more blobs of one of the two files
  reported on differently, which git does in an order of its own; a blob that
  cannot be read, or that is missing where a promisor remote is configured.
- A `--stdin-paths` line over 1 MiB.

`--stdin` and `--stdin-paths` read the process's standard input, as
`config --file -` does: `grft_command::run` takes no reader, so a program that
embeds grft cannot supply one.
