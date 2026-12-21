# scon

Lists the hosts in `~/.ssh/config`, or opens that file in an editor. It is a
Python script that needs Python 3.7 or later and no other packages.

```text
scon [regex]
scon [--edit|--help]
```

- `scon` lists the names on every `Host` line, sorted.
- `scon REGEX` lists only the lines that match a
  [Python regular expression](https://docs.python.org/3/library/re.html), such as
  `scon '^web|^db'`. Quote it, because the shell treats `|` and `*` as special
  characters. It exits with status 1 when nothing matches.
- `scon --edit`, or `-e`, opens the file with `$VISUAL`, which can include
  options such as `code -w`, or else with `vi`. It exits with the editor's status.
- `scon --help`, or `-h`, shows the usage.

Mistakes, such as an invalid regex or a missing file, exit with status 2. Only
lines that start with `Host ` count: `Match` blocks, indented `Host` lines, and
files named by `Include` are not listed.

## Install and test

`make install` copies the script to `$BINDIR`, which defaults to
`$HOME/.local/bin`, and `make test` runs the tests. Run both in this directory:
the top-level `Makefile` and CI cover only the Rust crates.
