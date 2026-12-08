use crate::config::{self, Config};
use crate::store::{Store, is_encrypted, run_interactive, update_footer, validate_author};
use crate::version;
use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use std::env;
use std::ffi::OsString;
use std::fs;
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
                settings.topic_dir = config::expand_home(dir)?;
            }
            execute(action, cli.expression, settings, cli.no_pager)?;
        }
    }
    Ok(())
}

fn resolve_aliases(mut args: Vec<OsString>) -> Result<Vec<OsString>> {
    let path = config_argument(&args).map_or_else(config::default_path, Ok)?;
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
            .write_all(&show_config(path)?)
            .context("write to stdout")?,
        ConfigAction::Edit => run_editor(path)?,
    }
    Ok(())
}

// The contents go out as they are, so that a file that isn't UTF-8 still prints.
fn show_config(path: &Path) -> Result<Vec<u8>> {
    let contents = fs::read(path).with_context(|| format!("read config {:?}", path))?;
    let mut shown = format!("# {}\n\n", path.display()).into_bytes();
    shown.extend_from_slice(&contents);
    if contents.last().is_some_and(|byte| *byte != b'\n') {
        shown.push(b'\n');
    }
    Ok(shown)
}

/// The `--config FILE` or `--config=FILE` value, if given.
fn config_argument(args: &[OsString]) -> Option<PathBuf> {
    args.iter().enumerate().skip(1).find_map(|(index, arg)| {
        if arg == "--config" {
            args.get(index + 1).map(PathBuf::from)
        } else {
            arg.to_str()?.strip_prefix("--config=").map(PathBuf::from)
        }
    })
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
        run_editor(temp.path())?;
        update_footer(temp.path(), &config.author_name, &config.author_email)?;
        store.encrypt(temp.path(), &path, &config.gpg_recipients)?;
        println!("Updated encrypted topic locally: {}", path.display());
        println!("Encrypted topics are not staged or committed to Git.");
        return Ok(());
    }
    run_editor(&path)?;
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

fn run_editor(path: &Path) -> Result<()> {
    let mut editor = editor(
        env::var_os("VISUAL"),
        env::var_os("EDITOR"),
        env::var_os("PATH"),
    )?;
    let program = editor.remove(0);
    let status = Process::new(&program)
        .args(editor)
        .arg(path)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status()
        .with_context(|| format!("run editor {program}"))?;
    if !status.success() {
        bail!("editor exited with {status}");
    }
    Ok(())
}

// The program and arguments from $VISUAL, or else $EDITOR, or else vim or vi.
// A variable that is set but can't be used is an error rather than skipped, so
// that the editor someone chose is never silently replaced.
fn editor(
    visual: Option<OsString>,
    editor: Option<OsString>,
    path: Option<OsString>,
) -> Result<Vec<String>> {
    let path = path.as_deref();
    for (name, value) in [("VISUAL", visual), ("EDITOR", editor)] {
        let Some(value) = value else { continue };
        let Some(text) = value.to_str() else {
            bail!("{name} is not valid UTF-8: {value:?}");
        };
        if text.trim().is_empty() {
            continue;
        }
        let words = editor_words(text);
        if !found(&words[0], path) {
            bail!("editor not found: {name} is {text:?}");
        }
        return Ok(words);
    }
    ["vim", "vi"]
        .into_iter()
        .find(|program| found(program, path))
        .map(|program| vec![program.to_string()])
        .context("no editor found: set VISUAL or EDITOR, or install vim or vi")
}

// A value that names a file as a whole is the program, so that its path may
// contain spaces. Otherwise it is split on whitespace into the program and its
// arguments. A leading ~/ in the program is the home directory.
fn editor_words(text: &str) -> Vec<String> {
    let whole = expand_tilde(text.trim());
    if whole.contains(std::path::is_separator) && Path::new(&whole).is_file() {
        return vec![whole];
    }
    let mut words: Vec<String> = text.split_whitespace().map(String::from).collect();
    words[0] = expand_tilde(&words[0]);
    words
}

fn expand_tilde(program: &str) -> String {
    match (program.strip_prefix("~/"), dirs::home_dir()) {
        (Some(rest), Some(home)) => home.join(rest).to_string_lossy().into_owned(),
        _ => program.to_string(),
    }
}

// Without PATH, the search uses the same default path that execvp does.
const DEFAULT_PATH: &str = "/usr/bin:/bin";

fn found(program: &str, path: Option<&std::ffi::OsStr>) -> bool {
    if program.contains(std::path::is_separator) {
        return executable(Path::new(program));
    }
    let path = path.unwrap_or(DEFAULT_PATH.as_ref());
    env::split_paths(path).any(|dir| executable(&dir.join(program)))
}

#[cfg(unix)]
fn executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path)
        .is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
}

// Elsewhere, such as on Windows, a program may also be named without one of the
// PATHEXT extensions, such as .exe.
#[cfg(not(unix))]
fn executable(path: &Path) -> bool {
    let extensions = env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into());
    path.is_file()
        || extensions
            .split(';')
            .filter(|extension| !extension.is_empty())
            .any(|extension| {
                let mut name = path.as_os_str().to_owned();
                name.push(extension);
                Path::new(&name).is_file()
            })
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
    fn finds_config_argument_in_either_form() {
        assert_eq!(
            config_argument(&args(&["topic", "--config", "a.yaml", "list"])),
            Some("a.yaml".into())
        );
        assert_eq!(
            config_argument(&args(&["topic", "--no-pager", "--config=b.yaml", "list"])),
            Some("b.yaml".into())
        );
        assert_eq!(config_argument(&args(&["topic", "list"])), None);
        assert_eq!(config_argument(&args(&["topic", "--config"])), None);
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
    fn show_config_heads_the_contents_with_the_path() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("topic.yaml");
        fs::write(&path, b"topic_dir: x # \xe9").unwrap();
        let mut expected = format!("# {}\n\n", path.display()).into_bytes();
        expected.extend_from_slice(b"topic_dir: x # \xe9\n");
        assert_eq!(show_config(&path).unwrap(), expected);
    }

    #[cfg(unix)]
    fn write_program(path: &Path, mode: u32) {
        use std::os::unix::fs::PermissionsExt;
        fs::write(path, "").unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }

    #[cfg(unix)]
    fn chosen(
        visual: Option<&str>,
        editor_var: Option<&str>,
        programs: &[&str],
    ) -> Result<Vec<String>> {
        let dir = tempfile::tempdir().unwrap();
        for program in programs {
            write_program(&dir.path().join(program), 0o755);
        }
        editor(
            visual.map(OsString::from),
            editor_var.map(OsString::from),
            Some(dir.path().as_os_str().to_owned()),
        )
    }

    #[cfg(unix)]
    #[test]
    fn editor_prefers_visual_then_editor_then_vim_then_vi() {
        let all = ["ed", "nano", "vim", "vi"];
        assert_eq!(
            chosen(Some("ed -p x"), Some("nano"), &all).unwrap(),
            ["ed", "-p", "x"]
        );
        assert_eq!(chosen(None, Some("nano"), &all).unwrap(), ["nano"]);
        assert_eq!(chosen(Some(""), Some(" "), &all).unwrap(), ["vim"]);
        assert_eq!(chosen(None, None, &["vi"]).unwrap(), ["vi"]);
    }

    #[cfg(unix)]
    #[test]
    fn editor_set_but_not_found_is_an_error() {
        let error = chosen(Some("ed"), Some("nano"), &["nano", "vi"]).unwrap_err();
        assert_eq!(error.to_string(), "editor not found: VISUAL is \"ed\"");
        let error = chosen(None, Some("vim"), &["vi"]).unwrap_err();
        assert_eq!(error.to_string(), "editor not found: EDITOR is \"vim\"");
        let error = chosen(None, None, &[]).unwrap_err();
        assert!(error.to_string().starts_with("no editor found"));
    }

    #[cfg(unix)]
    #[test]
    fn editor_must_be_executable() {
        let dir = tempfile::tempdir().unwrap();
        write_program(&dir.path().join("vim"), 0o644);
        write_program(&dir.path().join("vi"), 0o755);
        let path = Some(dir.path().as_os_str().to_owned());
        assert_eq!(editor(None, None, path).unwrap(), ["vi"]);
    }

    #[cfg(unix)]
    #[test]
    fn editor_rejects_a_value_that_is_not_utf8() {
        use std::os::unix::ffi::OsStringExt;
        let error = editor(Some(OsString::from_vec(vec![0xff])), None, None).unwrap_err();
        assert!(error.to_string().starts_with("VISUAL is not valid UTF-8"));
    }

    #[cfg(unix)]
    #[test]
    fn editor_path_may_contain_spaces() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("My Editor");
        write_program(&program, 0o755);
        let text = program.to_str().unwrap();
        assert_eq!(
            editor(Some(text.into()), None, None).unwrap(),
            [text.to_string()]
        );
    }

    #[test]
    fn editor_words_expand_a_leading_tilde() {
        let home = dirs::home_dir().unwrap();
        assert_eq!(
            editor_words("~/bin/no-such-editor -w"),
            [
                home.join("bin/no-such-editor")
                    .to_string_lossy()
                    .into_owned(),
                "-w".to_string()
            ]
        );
        assert_eq!(editor_words("ed ~/x"), ["ed", "~/x"]);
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
