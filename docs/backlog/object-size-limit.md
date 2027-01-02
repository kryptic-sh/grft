# Objects over 64 MiB cannot be read

2027-01-02

grft refuses to read the content of an object over 64 MiB, so `cat-file -p` and
`show` fail on one and `verify-pack` calls a valid pack that holds one bad. git
verifies such a pack and prints such a blob.

The cap keeps hostile input from using unbounded memory. What is missing is
reading a large object in pieces: hashing it for `verify-pack`, and writing it
out for `cat-file` and `show`. git has no such cap; above
`core.bigFileThreshold` it generally streams instead.
