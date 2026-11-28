# Test data

`sha-mbles-1.bin` is the first file of the SHA-mbles chosen-prefix SHA-1
collision (Gaëtan Leurent and Thomas Peyrin, 2020,
<https://sha-mbles.github.io/>), as it ships in the tests of the `sha1-checked`
crate (`tests/data/sha-mbles-1.bin` in sha1-checked 0.10.0), which is MIT OR
Apache-2.0. Its MIT license and copyright notice are in
[LICENSE-MIT](LICENSE-MIT).

Only the unit tests read it; it is left out of the published package.
