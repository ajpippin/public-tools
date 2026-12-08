use crate::config::{self, Config};
use crate::store::{Store, is_encrypted, run_interactive, update_footer, validate_author};
use crate::version;
use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use std::env;
use std::ffi::OsString;
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::{Command as Process, Stdio};

#[derive(Parser)]
#[command(
    name = "topic",
    about = "Browse and maintain a numbered personal topic library",
    disable_version_flag = true
)]
struct Cli {
    #[arg(
        long,
        global = true,
        value_name = "FILE",
        help = "YAML configuration file (or TOPIC_CONFIG)"
    )]
    config: Option<PathBuf>,
    #[arg(
        long,
        global = true,
        value_name = "DIR",
        help = "Override the configured topic directory"
    )]
    dir: Option<PathBuf>,
    #[arg(
        long,
        global = true,
        help = "Write topics directly instead of using less"
    )]
    no_pager: bool,
    #[arg(long, global = true, help = "Print version information")]
    version: bool,
    #[command(subcommand)]
    command: Option<Action>,
    #[arg(value_name = "EXPRESSION")]
    expression: Vec<String>,
}

#[derive(Subcommand)]
enum Action {
    /// Show, create, or edit the configuration file.
    Config {
        #[command(subcommand)]
        command: Option<ConfigAction>,
    },
    /// List topics.
    List { section: Option<String> },
    /// Display one or more topics.
    #[command(visible_alias = "p")]
    Print {
        #[arg(required = true)]
        topics: Vec<String>,
    },
    /// Search topic metadata.
    #[command(visible_alias = "s")]
    Search {
        #[arg(long = "all", help = "Search complete topic contents")]
        full: bool,
        expression: Vec<String>,
    },
    /// Edit, commit, and push a topic.
    Edit { topic: String },
    /// List section topics.
    Sections,
}

#[derive(Clone, Copy, Subcommand)]
enum ConfigAction {
    /// Show the configuration file's location and contents (the default).
    Print,
    /// Create the configuration file if it does not exist.
    Init,
    /// Edit the configuration file with $VISUAL, $EDITOR, vim, or vi.
    Edit,
}

pub fn run() -> Result<()> {
    let args = resolve_aliases(env::args_os().collect())?;
    let cli = Cli::parse_from(args);
    if cli.version {
        println!("{}", version::text());
        return Ok(());
    }
    let path = match cli.config {
        Some(path) => path,
        None => config::default_path()?,
    };
    match cli.command {
        // Before loading, so that a broken configuration can still be shown
        // and fixed.
        Some(Action::Config { command }) => {
            configure(command.unwrap_or(ConfigAction::Print), &path)?;
        }
        action => {
            let mut settings = config::load(&path)?;
            if let Some(dir) = cli.dir {
                settings.topic_dir =
                    tools_common::config::expand_home(dir).context("expand --dir")?;
            }
            execute(action, cli.expression, settings, cli.no_pager)?;
        }
    }
    Ok(())
}

fn resolve_aliases(mut args: Vec<OsString>) -> Result<Vec<OsString>> {
    let path =
        tools_common::config::config_argument(&args).map_or_else(config::default_path, Ok)?;
    // A missing file has no aliases of its own, so the defaults are right
    // until ensure creates it.
    let aliases = config::load(&path)
        .map(|c| c.aliases)
        .unwrap_or_else(|_| config::default_aliases());
    let command_index = next_word(&args, 1);
    if let Some(index) = command_index
        && let Some(target) = aliases.get(&args[index].to_string_lossy().into_owned())
    {
        args[index] = target.into();
    }
    // config init reports the file it creates itself.
    let initializing = command_index.is_some_and(|index| {
        args[index] == "config"
            && next_word(&args, index + 1).is_some_and(|next| args[next] == "init")
    });
    if !initializing && config::ensure(&path)? {
        eprintln!("created default configuration: {}", path.display());
    }
    Ok(args)
}

/// The index of the first argument from `start` on that isn't an option or the
/// value of `--config` or `--dir`.
fn next_word(args: &[OsString], start: usize) -> Option<usize> {
    let mut index = start;
    while index < args.len() {
        let argument = args[index].to_string_lossy();
        if matches!(argument.as_ref(), "--config" | "--dir") {
            index += 2;
        } else if argument.starts_with('-') {
            index += 1;
        } else {
            return Some(index);
        }
    }
    None
}

fn configure(command: ConfigAction, path: &Path) -> Result<()> {
    match command {
        ConfigAction::Init => {
            if config::initialize(path)? {
                println!("Created configuration: {}", path.display());
            } else {
                println!("Configuration already exists: {}", path.display());
            }
            return Ok(());
        }
        _ if !path.exists() => bail!("no configuration file at {}", path.display()),
        ConfigAction::Print => io::stdout()
            .write_all(&tools_common::config::show(path)?)
            .context("write to stdout")?,
        ConfigAction::Edit => tools_common::editor::edit(path)?,
    }
    Ok(())
}

fn execute(
    action: Option<Action>,
    expressions: Vec<String>,
    config: Config,
    no_pager: bool,
) -> Result<()> {
    let store = Store {
        dir: config.topic_dir.clone(),
        gpg_binary: config.gpg_binary.clone(),
    };
    match action {
        Some(Action::List { section }) => write_lines(store.list(section.as_deref(), false)?),
        Some(Action::Sections) => write_lines(store.list(None, true)?),
        Some(Action::Print { topics }) => display(&store, &topics, no_pager),
        Some(Action::Search { full, expression }) => search(&store, &expression, full, no_pager),
        Some(Action::Edit { topic }) => edit(&store, &config, &topic),
        None => search(&store, &expressions, false, no_pager),
        Some(Action::Config { .. }) => unreachable!(),
    }
}

fn search(store: &Store, terms: &[String], full: bool, no_pager: bool) -> Result<()> {
    let results = store.search(terms, full)?;
    if results.files.len() == 1 {
        return display(
            store,
            &[crate::store::topic_stem(&results.files[0]).unwrap()],
            no_pager,
        );
    }
    write_lines(results.lines)
}

fn display(store: &Store, topics: &[String], no_pager: bool) -> Result<()> {
    let mut content = String::new();
    for topic in topics {
        content.push_str(&store.read_topic(&store.find(topic)?)?);
    }
    if !no_pager && io::stdout().is_terminal() && command_exists("less") {
        let mut pager = Process::new("less")
            .args(["--quit-at-eof", "--no-init"])
            .stdin(Stdio::piped())
            .spawn()?;
        pager.stdin.take().unwrap().write_all(content.as_bytes())?;
        if pager.wait()?.success() {
            return Ok(());
        }
    }
    print!("{content}");
    Ok(())
}

fn edit(store: &Store, config: &Config, value: &str) -> Result<()> {
    validate_author(&config.author_name, &config.author_email)?;
    let path = store.find(value)?;
    if is_encrypted(&path) {
        if config.gpg_recipients.is_empty() {
            bail!("gpg_recipients is required to edit encrypted topics");
        }
        let mut temp = tempfile::NamedTempFile::new()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            temp.as_file()
                .set_permissions(std::fs::Permissions::from_mode(0o600))?;
        }
        temp.write_all(&store.read_data(&path)?)?;
        tools_common::editor::edit(temp.path())?;
        update_footer(temp.path(), &config.author_name, &config.author_email)?;
        store.encrypt(temp.path(), &path, &config.gpg_recipients)?;
        println!("Updated encrypted topic locally: {}", path.display());
        println!("Encrypted topics are not staged or committed to Git.");
        return Ok(());
    }
    tools_common::editor::edit(&path)?;
    update_footer(&path, &config.author_name, &config.author_email)?;
    let relative = path
        .file_name()
        .and_then(|v| v.to_str())
        .context("invalid topic filename")?;
    run_interactive(&store.dir, "git", &["add", "--", relative])?;
    let changed = Process::new("git")
        .args(["diff", "--cached", "--quiet", "--", relative])
        .current_dir(&store.dir)
        .status()?;
    if changed.success() {
        println!("No changes to commit.");
        return Ok(());
    }
    if changed.code() != Some(1) {
        bail!("check staged topic: git exited with {changed}");
    }
    let stem = Path::new(relative)
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy();
    run_interactive(
        &store.dir,
        "git",
        &[
            "commit",
            "-m",
            &format!("Update topic {stem}"),
            "--",
            relative,
        ],
    )?;
    println!("Pushing to Git...");
    run_interactive(&store.dir, "git", &["push", "origin"])
}

fn command_exists(name: &str) -> bool {
    env::var_os("PATH")
        .is_some_and(|paths| env::split_paths(&paths).any(|dir| dir.join(name).is_file()))
}
fn write_lines(lines: Vec<String>) -> Result<()> {
    for line in lines {
        println!("{line}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(values: &[&str]) -> Vec<OsString> {
        values.iter().map(OsString::from).collect()
    }

    #[test]
    fn config_defaults_to_print() {
        let parsed = |values: &[&str]| match Cli::try_parse_from(args(values)) {
            Ok(Cli {
                command: Some(Action::Config { command }),
                ..
            }) => Some(match command {
                None => "none",
                Some(ConfigAction::Print) => "print",
                Some(ConfigAction::Init) => "init",
                Some(ConfigAction::Edit) => "edit",
            }),
            _ => None,
        };
        assert_eq!(parsed(&["topic", "config"]), Some("none"));
        assert_eq!(parsed(&["topic", "config", "print"]), Some("print"));
        assert_eq!(parsed(&["topic", "config", "init"]), Some("init"));
        assert_eq!(parsed(&["topic", "config", "edit"]), Some("edit"));
        assert_eq!(parsed(&["topic", "config", "show"]), None);
        assert_eq!(parsed(&["topic", "init"]), None);
        assert_eq!(parsed(&["topic", "version"]), None);
    }

    #[test]
    fn next_word_skips_options_and_their_values() {
        let words = args(&[
            "topic",
            "--config",
            "c",
            "--dir=d",
            "config",
            "--no-pager",
            "init",
        ]);
        assert_eq!(next_word(&words, 1), Some(4));
        assert_eq!(next_word(&words, 5), Some(6));
        assert_eq!(next_word(&words, 7), None);
    }

    #[test]
    fn resolves_aliases_after_options() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("config.yaml");
        std::fs::write(&config, "aliases: {zz: list}\n").unwrap();
        let config_flag = format!("--config={}", config.display());
        for prefix in [
            vec!["topic", "--config", config.to_str().unwrap()],
            vec!["topic", &config_flag, "--dir", "zz"],
            vec!["topic", &config_flag, "--dir=zz", "--no-pager"],
        ] {
            let mut input = prefix.clone();
            input.extend(["zz", "zz"]);
            let mut expected = prefix;
            expected.extend(["list", "zz"]);
            assert_eq!(resolve_aliases(args(&input)).unwrap(), args(&expected));
        }
    }
}
