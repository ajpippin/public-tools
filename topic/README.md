# topic

A Rust personal topic-library tool. Topics are four-digit `.txt` or `.md`
files, optionally encrypted with GPG. `TOPIC_CONFIG`, `--config`, and `--dir`
provide overrides. Without an override, the configuration is the first of these that exists:

1. `$XDG_CONFIG_HOME/tools/topic.yaml`
2. `~/.config/tools/topic.yaml`
3. `$XDG_CONFIG_HOME/topic.yaml`
4. `~/.config/topic.yaml`

`XDG_CONFIG_HOME` is skipped when it is unset, empty, or relative.
When none exists, the first is used.

When this file is missing, `topic` creates it automatically with every setting
shown as a commented-out default. Existing files are never rewritten during
startup.

```text
topic list [section]
topic sections
topic print <topic>...
topic search [--all] [expression]...
topic edit <topic>
topic config [print | init | edit]
topic --version
```

Search is the default action. Command aliases are configurable, with `s` for
`search` and `p` for `print` enabled by default. Run `topic --help` for the
complete command and option reference.

Install the optimized release binary into `$BINDIR`, which defaults to
`$HOME/.local/bin`:

```sh
make -f .makefile install
```

`config` works with the configuration file:

- `config print`, or `config` alone, prints the file's path as a `# path` line,
  then a blank line, then the file's contents.
- `config init` creates the file with every setting commented out, and never
  overwrites an existing one. Other commands create a missing file too, so it
  is mainly for creating one at a `--config` path.
- `config edit` opens the file in the editor, as below.

`config print` and `config edit` don't parse the file, so they work when it is
broken. Aliases need a valid file, so type the command itself, such as
`topic config edit`, to fix a broken one.

`topic edit` and `topic config edit` use `$VISUAL`, or else `$EDITOR`, or else
the first of `vim` and `vi` that is found. `$VISUAL` and `$EDITOR` can include
options, such as `code -w`: a value is split on whitespace unless all of it
names a file, so an editor's path can contain spaces, and a leading `~/` is the
home directory. If `$VISUAL` or `$EDITOR` is set but its program isn't found,
or no editor is found at all, they stop with an error.

`topic edit` launches the editor, refreshes the canonical
timestamp footer, and stages, commits, and pushes plaintext topics. Encrypted
topics are decrypted into a mode-0600 temporary file and re-encrypted for all
configured recipients; they are never staged or pushed.
