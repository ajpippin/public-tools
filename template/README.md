# template

A Rust edition of the historical [`../docs/template.cc`](../docs/template.cc)
file generator.

```text
template [--template name] [--force|--backup] <target>...
template list
template show [substitution]
template config [print | init | edit]
template --version
```

Templates are selected by `--template`, by an exact template matching the
target filename, or by the target extension. Compound `.ch` and `.cchh`
targets create `.c`/`.h` and `.cc`/`.hh` pairs respectively.

Install the release binary into `$BINDIR` (default `$HOME/.local/bin`) and the
maintained templates into `$TEMPLATE_DIR` (default
`$HOME/.local/etc/templates.d`):

```sh
make -f .makefile install
```

To install only the bundled templates:

```sh
make -f .makefile install-templates
```

Template installation never overwrites an existing file with different
contents. Modified templates are retained and reported as warnings while all
other missing templates continue to install.

Without an override, the configuration is the first of these that exists:

1. `$XDG_CONFIG_HOME/tools/template.yaml`
2. `~/.config/tools/template.yaml`
3. `$XDG_CONFIG_HOME/template.yaml`
4. `~/.config/template.yaml`

`XDG_CONFIG_HOME` is skipped when it is unset, empty, or relative.
When none exists, the first is used. `TEMPLATE_CONFIG` and `--config` override
the lookup. Run
`template config init` to create a starter configuration; `TEMPLATE_DIR` remains
supported as an additional path list when no configuration file exists.
The file is also created automatically when missing, with every setting shown
as a commented-out default; existing files are not rewritten during startup.

`config` works with the configuration file:

- `config print`, or `config` alone, prints the file's path as a `# path` line,
  then a blank line, then the file's contents.
- `config init` creates the file with every setting commented out, and never
  overwrites an existing one.
- `config edit` opens the file with `$VISUAL`, or else `$EDITOR`, or else the
  first of `vim` and `vi` that is found. If `$VISUAL` or `$EDITOR` is set but
  its program isn't found, or no editor is found at all, it stops with an error.

Like the other commands, `config print` and `config edit` create a missing file
first. They don't parse it, so they work when it is broken.

A word that isn't a command is a target, so `template init` and
`template version` now try to create files named `init` and `version`, and
fail unless there is a template of that name.

Existing targets prompt before replacement. Use `--force` to overwrite or
`--backup` to preserve the old target with a trailing `~`.
