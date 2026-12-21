# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Repository layout

Four Rust CLI crates, `ollama-shelf`, `template`, `topic`, and `ytd`, and `common`, a library crate (`tools-common`) that they share as a path dependency. `scon` is a standalone Python script, using only the standard library, with its own `Makefile` and `unittest` tests; the top-level `Makefile`, CI and SonarQube don't cover it, so test it with `make -C scon test`. Its optional configuration, `scon.toml`, is found in the same order as the Rust tools' files (`SCON_CONFIG`), and its `config` commands are `show`, `edit` and `init` (to stdout), as in `tt`. `make -C scon install` writes the version (a `scon-v*` tag or `dev`, and the commit) into the installed copy. There is no Cargo workspace and no root `Cargo.toml`, so `cargo` commands must run inside a crate directory or use `--manifest-path`. Each crate has its own `Cargo.lock` and `target/`.

Each tool's README is its full command and configuration reference. `docs/` holds the original shell and C++ sources and the prompt used for the first port; nothing builds from it.

## Commands

Omit `TOOL=` to run against every tool.

```sh
make build [TOOL=topic]
make lint [TOOL=topic]      # rustfmt --check, then Clippy with -D warnings
make test [TOOL=topic]
make check [TOOL=topic]     # lint, then test
make coverage [TOOL=topic]  # needs cargo-llvm-cov and llvm-tools-preview
make cross [TOOL=topic]     # Docker buildx: dist/<tool>/<tool>-{linux-amd64,linux-arm64,macos-universal}
```

Run a single test, or only the integration tests:

```sh
cargo test --manifest-path topic/Cargo.toml find_rejects_ambiguous_topics
cargo test --manifest-path topic/Cargo.toml --test cli
```

Each tool also has its own `Makefile`, with `build`, `install` (to `$BINDIR`, default `~/.local/bin`), `test` and `clean` goals. Its `test` target runs Clippy too, unlike the top-level `test` target.

## Architecture

All the Rust tools share a shape: `main.rs` calls `cli::run()` and prints errors with `{error:#}`, and `cli.rs` holds the clap definitions and command dispatch. `config.rs` handles the configuration, which is YAML except in `ytd`, where it is TOML. The domain logic is in `template/src/engine.rs` and `topic/src/store.rs`; `ollama-shelf` keeps its logic in `cli.rs` and `config.rs`, and `ytd` adds `ytd/src/transcript.rs`. Code that would otherwise be copied between tools goes in `common`: `tools_common::config` finds the configuration file (`default_path`), finds `--config` before clap runs (`config_argument`), expands `~` (`expand_home`), formats and prints `config print` output (`show`, `print`), and phrases `config init`'s result (`init_message`); and `tools_common::editor` chooses and runs the editor (`$VISUAL`, `$EDITOR`, `vim`, then `vi`). SonarQube fails the build on duplicated lines, so put new shared behavior there rather than copying it. The rest of each tool's shape is still repeated by design.

### Configuration

- Lookup order is `--config`, then the tool's env var (`OLLAMA_SHELF_CONFIG`, `TEMPLATE_CONFIG`, `TOPIC_CONFIG`, `YTD_CONFIG`), then the first existing file of `$XDG_CONFIG_HOME/tools/<file>`, `~/.config/tools/<file>`, `$XDG_CONFIG_HOME/<file>`, and `~/.config/<file>`, where `<file>` is `shelves.yaml`, `template.yaml`, `topic.yaml`, or `ytd.toml`. With none existing, the first candidate is used. `common/src/config.rs` holds this order.
- `config::ensure` creates a missing file on any normal run, and an existing file is never rewritten. `ytd` is the exception: it has no `ensure`, stops with an error and its help when the file is missing, and `ytd config init` prints the starter text to stdout.
- The generated file shows every default as a commented-out value. New settings must be added to that starter text as well as the structs; unit tests in `config.rs` check that the starter config stays in step with the defaults.

### Tool-specific behavior

- `topic`: aliases are resolved by `resolve_aliases`, which rewrites `argv` before clap parses it. This means configuration is loaded ahead of argument parsing, and `config_argument` has to find `--config` by hand in both the `--config FILE` and `--config=FILE` forms.
- `topic`: `edit` runs the editor, updates the footer, and commits and pushes through `git`. `config` (`print`, the default, `init` and `edit`) runs before the configuration is loaded, so it works on a broken file, and `resolve_aliases` skips `ensure` for `config init` so that it can report the file it creates. Encrypted topics go through the configured `gpg` binary.
- `template`: `template/template.d/` holds the bundled templates, which are data files rather than code. `config` (`print`, the default, `init` and `edit`) runs before the configuration is loaded, so it works on a broken file. `install` copies them to `~/.local/etc/templates.d` and keeps any local file whose contents differ.
- `ollama-shelf`: talks to Ollama only through its HTTP API at the profile's `ollama_host_url`, which may be a remote server; it never runs an `ollama` binary. Shelves are selected per host from the configuration file. `config` (`print`, the default, `init` and `edit`) runs before the configuration is loaded, so it works on a broken file.
- `ytd`: `get` and `list` each build a `yt-dlp` command from the configuration and the command line. URLs follow a `--` so that they can never be read as options. Like `topic`, it loads configuration ahead of argument parsing, because `expand_aliases` rewrites `argv` before clap parses it. `protect_video_ids` then turns video IDs that start with `-` into URLs, so that clap doesn't read them as options. `run` tries clap once first, so that `config`, `examples`, `--help`, and `--version` work without a usable configuration; `without_settings` handles `config` and `examples`, and runs again after alias expansion. `get --transcript` has `yt-dlp` write SRT files to a temporary directory, then `transcript.rs` converts them to plain text in the download directory. The `[env]` table in `ytd.toml` sets default environment variables for `yt-dlp`, used only when a variable is not already set.
- `template` and `topic` use a `build.rs` to embed the Git commit and Git version for `version.rs`, through tool-prefixed env vars. `ytd` uses a `build.rs` to embed its release tag (a `ytd-v*` tag, shown without the `ytd-` prefix, or `dev`) and the 7-character commit SHA for `--version`. `ollama-shelf` has neither file.

## Testing conventions

- Unit tests sit in `#[cfg(test)]` modules next to the code. CLI integration tests are in each crate's `tests/cli.rs`, using `assert_cmd`.
- CLI tests must not touch the real `HOME`. Fixtures set `HOME` to a temp directory and remove the tool's env-var overrides and `XDG_CONFIG_HOME`; follow the existing fixture in that crate's `tests/cli.rs` when adding tests.
- External programs are faked rather than required: stub Ollama HTTP servers for `ollama-shelf`, a fake `gpg`, scripted editors, and a Git checkout with a bare origin for `topic`, and a fake `yt-dlp` that records its arguments for `ytd`.

## CI and adding a tool

`.github/workflows/ci.yml` (GitHub Actions) runs lint, coverage, Trivy, and SonarQube on every push to every branch. Jobs run on `ubuntu-latest` unless the `RUNS_ON` repository variable names other runners as JSON, and SonarQube is skipped when the `SONAR_HOST_URL` variable is unset. The makefile discovers crates automatically through `*/Cargo.toml`, and its `LIBRARIES` list keeps `common` out of `install` and `cross`. CI does not discover them: a new crate must also be added to the target-directory cache paths and the `for tool in ...` check in `.github/workflows/ci.yml`, and to the source, test, and LCOV paths in `sonar-project.properties` (`common` has no `tests/` directory, so it has no test path).

## Project records

`COMPLETED.md` logs finished work and `TASKS.md` tracks outstanding tasks. Update them when completing notable work. `topic/TODO.md` lists ideas for `topic`.
