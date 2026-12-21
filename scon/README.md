# scon

Lists the hosts in `~/.ssh/config`, or opens that file in an editor. It is a
Python script that needs no other packages. It runs on Python 3.7 or later, and
needs 3.11 to read a configuration file.

```text
scon [--config FILE] [regex]
scon [--config FILE] config [show|edit|init]
scon [--edit|--help|--version]
```

- `scon` lists the names on every `Host` line, sorted.
- `scon REGEX` lists only the lines that match a
  [Python regular expression](https://docs.python.org/3/library/re.html), such as
  `scon '^web|^db'`. Quote it, because the shell treats `|` and `*` as special
  characters. It exits with status 1 when nothing matches.
- `scon -- REGEX` searches for text that would otherwise be read as an option or
  as the `config` command, such as `scon -- config`.
- `scon --edit`, or `-e`, opens the file with `$VISUAL`, or else `$EDITOR`, or
  else the first of `vim` and `vi` that it finds. The variables can include
  options, such as `code -w`. If one is set but its program isn't found, that is
  an error. It exits with the editor's status.
- `scon --help`, or `-h`, shows the usage.
- `scon --version`, or `-V`, prints the release on the commit that was installed
  (or `dev`) and the 7-character commit SHA, such as `scon v1.0 ada7205`. A
  release is a Git tag such as `scon-v1.0`, shown without its `scon-` prefix;
  other tools' tags are ignored. `make install` writes the version into the
  installed copy, so use it rather than copying the script.

Mistakes, such as an invalid regex or a missing file, exit with status 2. Only
lines that start with `Host ` count: `Match` blocks, indented `Host` lines, and
files named by `Include` are not listed.

## Configuration

The configuration file is optional. `--config` and `SCON_CONFIG` name one, which
then has to exist. Otherwise it is the first of these that exists:

1. `$XDG_CONFIG_HOME/tools/scon.toml`
2. `~/.config/tools/scon.toml`
3. `$XDG_CONFIG_HOME/scon.toml`
4. `~/.config/scon.toml`

| Setting      | Default         | Purpose                                |
| ------------ | --------------- | -------------------------------------- |
| `ssh_config` | `~/.ssh/config` | The SSH configuration to list and edit |

- `scon config show`, or `scon config` alone, prints the file's location and the
  settings in effect.
- `scon config edit` opens the file in the same editor as `--edit`, even when it
  is broken.
- `scon config init` prints an example file, with every setting commented out. To
  create the file from it:

  ```sh
  mkdir -p ~/.config/tools
  scon config init > ~/.config/tools/scon.toml
  ```

## Install and test

`make install` copies the script to `$BINDIR`, which defaults to
`$HOME/.local/bin`, and `make test` runs the tests. Run both in this directory:
the top-level `Makefile` and CI cover only the Rust crates.
