# `hash-object` refuses some of what git does

2027-01-02

Each of these is refused as not implemented, before anything is printed or
written for it.

- A file git may convert: grft has no line-end, `ident`, `working-tree-encoding`
  or `filter` conversion. This lasts until the conversions are built, which
  `add` needs. grft refuses a blob with a path where:
  - an attributes file that git reads for the path names one of those attributes
    on any line, whatever the line's pattern: patterns are not matched;
  - git would warn about such a file (a line of 2048 bytes or more, a negative
    pattern, a refused attribute name, a macro below the top of the work tree),
    or the file is a link or cannot be read;
  - `attr.tree` or `GIT_ATTR_SOURCE` is set, or a `filter.*` setting is one git
    refuses;
  - `core.autocrlf` is on and the content has CRLF, even a binary file's, which
    git leaves alone;
  - with `-w`, `core.autocrlf=true` and `core.safecrlf` not false, the content
    has any line feed, which is nearly every text file.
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
- `--help` and `--git-completion-helper`.

`--stdin` and `--stdin-paths` read the process's standard input, as
`config --file -` does: `grft_command::run` takes no reader, so a program that
embeds grft cannot supply one.
