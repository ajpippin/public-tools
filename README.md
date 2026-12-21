# tools

Small standalone command-line utilities, implemented in Rust except for `scon`,
which is a Python script.

## Included tools

### `ollama-shelf`

Manages host-specific collections of Ollama models on a local or remote Ollama
server. It can list and pull curated models, report storage use, remove models
outside the configured shelf, benchmark models, and select a model for a
described task.

### `scon`

Lists the hosts in `~/.ssh/config`, all of them or those matching a regular
expression, or opens the file in an editor. The top-level `Makefile` and CI
don't cover it: use `make -C scon test` and `make -C scon install`.

### `template`

Creates files from reusable templates. It supports filename- and
extension-based template selection, substitutions, compound C/C++ targets, and
safe overwrite or backup handling. The repository includes 27 bundled
templates.

### `topic`

Browses and maintains a numbered personal topic library. It supports listing,
searching, sections, configurable command aliases, editing with canonical
timestamps, Git updates, and optional GPG-encrypted topics.

### `ytd`

Wraps yt-dlp. `get` downloads videos, audio, or transcripts using a configured
directory, file name template, and default options, and `list` shows the videos
in a playlist or channel without downloading them. `examples` shows example
`get` commands, and `config` prints, creates, or edits the configuration.

Each tool has its own README with its complete command and configuration
reference.

## Build and test

The top-level `Makefile` automatically discovers Rust tools in this
directory. `common` is a library that the tools share, not a tool: `build`,
`lint`, `test`, `coverage` and `clean` include it, and `install` and `cross`
skip it.

```sh
# Build, lint, or test every tool
make build
make lint      # rustfmt --check and Clippy with warnings denied
make test
make check     # lint, then test

# Run tests under cargo-llvm-cov and write coverage/<tool>.lcov
make coverage

# Build Linux amd64, Linux arm64 and macOS universal binaries in Docker,
# into dist/<tool>/<tool>-<platform>
make cross

# Operate on one tool
make build TOOL=topic
make test TOOL=template

# List discovered tools and makefile usage
make list
make help
```

Release builds use Cargo's standard optimized release profile.

`coverage` requires `cargo-llvm-cov` and the `llvm-tools-preview` rustup
component.

`cross` requires Docker with buildx. It builds with `cross.Dockerfile`, on a
buildx builder named `multiplatform` (or `BUILDER=name`) that it creates the
first time. Everything compiles on the machine's own architecture and
cross-compiles to each platform with
[cargo-zigbuild](https://github.com/rust-cross/cargo-zigbuild), so nothing runs
under emulation. The Linux binaries are statically linked against musl and run
on any distribution. The macOS binaries run on both Apple Silicon and Intel.

## Continuous integration

The GitHub Actions workflow `.github/workflows/ci.yml` runs on every push to
every branch: lint, then tests with coverage; a Trivy filesystem scan
(vulnerabilities, secrets, and misconfigurations; fails on fixable HIGH or
CRITICAL findings) alongside them; then, once both pass, a SonarQube analysis
that imports the LCOV coverage and waits for the quality gate.

Jobs run in containers on GitHub-hosted `ubuntu-latest` unless the `RUNS_ON`
repository variable names other runners as JSON, such as
`["self-hosted","linux","x64"]`.

SonarQube settings are in `sonar-project.properties` (project key `PUB`). The
analysis needs the `SONAR_HOST_URL` repository variable and the `SONAR_TOKEN`
repository secret, and is skipped when `SONAR_HOST_URL` is not set.

## Install

Install every binary:

```sh
make install
```

Install one binary:

```sh
make install TOOL=ollama-shelf
```

`BINDIR` defaults to `$HOME/.local/bin` and can be overridden:

```sh
make install BINDIR=/custom/bin
```

Installing `template` also installs its bundled templates under
`$HOME/.local/etc/templates.d`. Existing templates with different contents are
preserved and reported as warnings; installation continues for other missing
templates.

## Configuration

The tools keep their configuration files together:

```text
~/.config/tools/
├── shelves.yaml
├── template.yaml
├── topic.yaml
└── ytd.toml
```

Without an override, each tool uses the first of these that exists, and the
first when none does: `$XDG_CONFIG_HOME/tools/<file>`, `~/.config/tools/<file>`,
`$XDG_CONFIG_HOME/<file>`, then `~/.config/<file>`. `XDG_CONFIG_HOME` is skipped
when it is unset, empty, or relative.

Each binary automatically creates its missing configuration file with all
built-in defaults shown as commented-out values. Existing files are never
rewritten during startup. Each tool also supports its environment-variable and
`--config` overrides.

`ytd` uses TOML. It doesn't create its file:
it stops with an error when the file is missing, and `ytd config init` prints a
default configuration to create it from.

## Clean

```sh
# Remove build artifacts, coverage and dist/ for every tool
make clean

# Remove build artifacts for one tool
make clean TOOL=topic
```

See [COMPLETED.md](COMPLETED.md) for the conversion and setup work already
completed. [TASKS.md](TASKS.md) records the current outstanding-task status.
