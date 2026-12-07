use crate::config::{self, Config};
use crate::transcript;
use anyhow::{Context, Result, anyhow, bail};
use clap::{Args, CommandFactory, Parser, Subcommand, ValueEnum};
use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::ffi::OsString;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

const LIST_TEMPLATE: &str = "%(title)s [%(id)s]";
const VIDEO_URL: &str = "https://www.youtube.com/watch?v=";
const PLAYLIST_URL: &str = "https://www.youtube.com/playlist?list=";
const COMMANDS: [&str; 5] = ["get", "list", "config", "examples", "help"];
const EXAMPLES: &str = r#"Examples of saving files with ytd get. A URL can also be a bare video ID.

The video, as MP4 (the default):
  ytd get 'https://www.youtube.com/watch?v=VIDEO'
  ytd get --video 'https://www.youtube.com/watch?v=VIDEO'
  ytd get --type mp4 'https://www.youtube.com/watch?v=VIDEO'

The audio, as MP3:
  ytd get --audio 'https://www.youtube.com/watch?v=VIDEO'
  ytd get --type mp3 'https://www.youtube.com/watch?v=VIDEO'

The captions, as plain text:
  ytd get --transcript 'https://www.youtube.com/watch?v=VIDEO'
  ytd get --type txt --lang 'en,fr' 'https://www.youtube.com/watch?v=VIDEO'

Several formats at once:
  ytd get --type mp4,mp3 'https://www.youtube.com/watch?v=VIDEO'
  ytd get --audio --transcript 'https://www.youtube.com/watch?v=VIDEO'
  ytd get --type all 'https://www.youtube.com/watch?v=VIDEO'

Somewhere other than the configured download directory:
  ytd get --audio --dir ~/Music 'https://www.youtube.com/watch?v=VIDEO'

A whole playlist, or several URLs:
  ytd get --audio 'https://www.youtube.com/playlist?list=PLAYLIST'
  ytd get --type mp4,txt 'https://www.youtube.com/watch?v=VIDEO&list=PLAYLIST' -- --yes-playlist
  ytd get VIDEO1 VIDEO2 VIDEO3

With yt-dlp options after --:
  ytd get 'https://www.youtube.com/watch?v=VIDEO' -- --format 'bestvideo[height<=1080]+bestaudio'
"#;
// Under scratch, the videos that yt-dlp saved, for extracting their audio.
const VIDEOS: &str = "videos";

#[derive(Parser)]
#[command(
    name = "ytd",
    version = concat!(env!("YTD_GIT_TAG"), " ", env!("YTD_GIT_SHA")),
    about = "Download videos and audio with yt-dlp"
)]
struct Cli {
    #[arg(
        long,
        global = true,
        value_name = "FILE",
        help = "TOML configuration file (or YTD_CONFIG)"
    )]
    config: Option<PathBuf>,
    #[command(subcommand)]
    command: Action,
}

#[derive(Subcommand)]
enum Action {
    /// Download videos, audio, or transcripts.
    Get {
        #[arg(
            long,
            value_name = "DIR",
            help = "Override the configured download directory"
        )]
        dir: Option<PathBuf>,
        #[arg(
            long = "type",
            value_name = "TYPES",
            value_delimiter = ',',
            help = "What to save: mp4, mp3, txt, or all, comma-separated [default: mp4]"
        )]
        types: Vec<Kind>,
        #[arg(long, help = "Save the video as MP4, the same as --type mp4")]
        video: bool,
        #[arg(long, help = "Save the audio as MP3, the same as --type mp3")]
        audio: bool,
        #[arg(long, help = "Save the captions as plain text, the same as --type txt")]
        transcript: bool,
        #[arg(
            long,
            value_name = "LANGS",
            help = "Transcript languages, as yt-dlp's --sub-langs takes them [default: en]"
        )]
        lang: Option<String>,
        #[command(flatten)]
        target: Target,
    },
    /// List the videos in a playlist or channel without downloading them.
    List {
        #[arg(long, help = "Print a title and ID line per video instead of JSON")]
        text: bool,
        #[command(flatten)]
        target: Target,
    },
    /// Show examples of saving videos, audio, and transcripts with get.
    Examples,
    /// Show, print a default for, or edit the configuration file.
    Config {
        #[command(subcommand)]
        command: Option<ConfigAction>,
    },
}

#[derive(Clone, Copy, Subcommand)]
enum ConfigAction {
    /// Show the configuration file's location and contents (the default).
    Print,
    /// Print a default configuration file.
    Init,
    /// Edit the configuration file with $VISUAL, $EDITOR, vim, or vi.
    Edit,
}

// The order here is the order of the downloads.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, ValueEnum)]
enum Kind {
    #[value(help = "The video, as MP4")]
    Mp4,
    #[value(help = "The audio, as MP3")]
    Mp3,
    #[value(help = "The captions, as plain text")]
    Txt,
    #[value(help = "All three")]
    All,
}

#[derive(Args)]
struct Target {
    #[arg(value_name = "URL", required = true)]
    urls: Vec<String>,
    #[arg(
        last = true,
        value_name = "YT_DLP_ARG",
        help = "Passed to yt-dlp as is"
    )]
    passthrough: Vec<String>,
}

pub fn run() -> Result<()> {
    let args: Vec<OsString> = env::args_os().collect();
    let first = Cli::try_parse_from(&args);
    if let Err(error) = &first
        && !error.use_stderr()
    {
        error.exit();
    }
    // Found once, so that config print and edit use the file that the aliases
    // came from, even if an alias adds a --config of its own.
    let path = config_path(&args);
    let settings = match load_settings(&path) {
        Ok(settings) => settings,
        Err(error) => return without_a_configuration(error, first, &args, &path),
    };
    let cli = Cli::parse_from(protect_video_ids(expand_aliases(args, &settings.aliases)));
    if without_settings(&cli, &path)? {
        return Ok(());
    }
    download(&cli.command, &settings)
}

fn config_path(args: &[OsString]) -> Result<PathBuf> {
    match config_argument(args) {
        Some(path) => Ok(path),
        None => config::default_path(),
    }
}

fn load_settings(path: &Result<PathBuf>) -> Result<Config> {
    match path {
        Ok(path) if path.exists() => config::load(path),
        Ok(path) => Err(anyhow!("{}", missing_config(path))),
        Err(error) => Err(anyhow!("{error:#}")),
    }
}

// config and examples have to work when the configuration is missing or
// broken, or can't even be located. When it loads, they wait for alias
// expansion like the others, so that an alias such as "config edit" takes
// effect. Other commands stop with the configuration's error.
fn without_a_configuration(
    error: anyhow::Error,
    first: Result<Cli, clap::Error>,
    args: &[OsString],
    path: &Result<PathBuf>,
) -> Result<()> {
    match first {
        Ok(cli) if without_settings(&cli, path)? => Ok(()),
        // With no configuration there are no aliases, so a mistake in these
        // commands is a usage error rather than a configuration one.
        Err(usage) if matches!(command_word(args), Some("config" | "examples")) => usage.exit(),
        _ => Err(error),
    }
}

// Runs yt-dlp once per invocation, then makes the MP3s and the transcripts
// from what it saved.
fn download(command: &Action, settings: &Config) -> Result<()> {
    let scratch = tempfile::tempdir().context("create temporary directory")?;
    for args in invocations(command, settings, scratch.path())? {
        run_yt_dlp(settings, args)?;
    }
    let kinds = kinds(command)?;
    if extracts_audio(&kinds) {
        extract_audio(&settings.ffmpeg_binary, &scratch.path().join(VIDEOS))?;
    }
    if let Action::Get { dir, .. } = command
        && kinds.contains(&Kind::Txt)
    {
        for path in transcript::save(scratch.path(), &output_dir(dir, settings)?)? {
            println!("{}", path.display());
        }
    }
    Ok(())
}

fn run_yt_dlp(settings: &Config, args: Vec<OsString>) -> Result<()> {
    let binary = &settings.yt_dlp_binary;
    let status = Command::new(binary)
        .args(args)
        .envs(
            settings
                .env
                .iter()
                .filter(|(name, _)| env::var_os(name).is_none()),
        )
        .status()
        .with_context(|| format!("run {binary}"))?;
    if !status.success() {
        bail!("{binary} failed: {status}");
    }
    Ok(())
}

// The first word that isn't --config or its value: the command, unless it is an
// alias.
fn command_word(args: &[OsString]) -> Option<&str> {
    let mut words = args.iter().skip(1);
    while let Some(word) = words.next() {
        let word = word.to_str()?;
        if word == "--config" {
            words.next();
        } else if !word.starts_with("--config=") {
            return Some(word);
        }
    }
    None
}

// Runs the commands that need no usable configuration, so that they work when
// the file is broken, and returns false for the others. Only config print and
// edit use the path.
fn without_settings(cli: &Cli, path: &Result<PathBuf>) -> Result<bool> {
    let command = match &cli.command {
        Action::Examples => {
            print!("{EXAMPLES}");
            return Ok(true);
        }
        Action::Config { command } => command,
        _ => return Ok(false),
    };
    let command = command.unwrap_or(ConfigAction::Print);
    if let ConfigAction::Init = command {
        print!("{}", config::STARTER);
        return Ok(true);
    }
    let path = path.as_ref().map_err(|error| anyhow!("{error:#}"))?;
    if !path.exists() {
        bail!("{}", missing_config(path));
    }
    match command {
        ConfigAction::Print => std::io::stdout()
            .write_all(&show_config(path)?)
            .context("write to stdout")?,
        _ => edit_config(path)?,
    }
    Ok(true)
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

fn edit_config(path: &Path) -> Result<()> {
    let mut editor = editor(
        env::var_os("VISUAL"),
        env::var_os("EDITOR"),
        env::var_os("PATH"),
    )?;
    let program = editor.remove(0);
    let status = Command::new(&program)
        .args(editor)
        .arg(path)
        .status()
        .with_context(|| format!("run {program}"))?;
    if !status.success() {
        bail!("{program} failed: {status}");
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

// With both the video and the audio wanted, the audio comes from the
// downloaded video rather than a second download.
fn extracts_audio(kinds: &[Kind]) -> bool {
    kinds.contains(&Kind::Mp4) && kinds.contains(&Kind::Mp3)
}

// Saves the audio of each video listed in `videos` as MP3 beside it, with the
// quality yt-dlp's --audio-format mp3 gives by default.
fn extract_audio(ffmpeg: &str, videos: &Path) -> Result<()> {
    let list = fs::read_to_string(videos).unwrap_or_default();
    let mut paths: Vec<&str> = list.lines().filter(|line| !line.is_empty()).collect();
    paths.dedup();
    if paths.is_empty() {
        bail!("no video downloaded to extract the audio from");
    }
    for video in paths {
        let audio = Path::new(video).with_extension("mp3");
        let status = Command::new(ffmpeg)
            .args(["-nostdin", "-loglevel", "error", "-y", "-i"])
            .arg(video)
            .args(["-vn", "-codec:a", "libmp3lame", "-q:a", "5"])
            .arg(&audio)
            .status()
            .with_context(|| format!("run {ffmpeg}"))?;
        if !status.success() {
            bail!("{ffmpeg} failed: {status}");
        }
        println!("{}", audio.display());
    }
    Ok(())
}

// What get saves, in download order. --video, --audio, and --transcript add to
// --type, and nothing chosen means the video.
fn kinds(action: &Action) -> Result<Vec<Kind>> {
    let Action::Get {
        types,
        video,
        audio,
        transcript,
        lang,
        ..
    } = action
    else {
        return Ok(vec![]);
    };
    let mut kinds: BTreeSet<Kind> = types
        .iter()
        .flat_map(|kind| match kind {
            Kind::All => vec![Kind::Mp4, Kind::Mp3, Kind::Txt],
            kind => vec![*kind],
        })
        .collect();
    if *video {
        kinds.insert(Kind::Mp4);
    }
    if *audio {
        kinds.insert(Kind::Mp3);
    }
    if *transcript {
        kinds.insert(Kind::Txt);
    }
    if kinds.is_empty() {
        kinds.insert(Kind::Mp4);
    }
    if lang.is_some() && !kinds.contains(&Kind::Txt) {
        bail!("--lang needs --type txt or --transcript");
    }
    Ok(kinds.into_iter().collect())
}

fn missing_config(path: &Path) -> String {
    let mkdir = path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .map_or(String::new(), |dir| {
            format!("  mkdir -p \"{}\"\n", dir.display())
        });
    format!(
        "no configuration file at {path}\n\nCreate one with:\n{mkdir}  ytd config init > \"{path}\"\n\n{help}",
        path = path.display(),
        help = Cli::command().render_help().to_string().trim_end(),
    )
}

// Aliases are in the configuration, so --config is found before clap runs.
fn config_argument(args: &[OsString]) -> Option<PathBuf> {
    let options = &args[..args
        .iter()
        .position(|arg| arg == "--")
        .unwrap_or(args.len())];
    options.iter().enumerate().skip(1).find_map(|(index, arg)| {
        if arg == "--config" {
            options.get(index + 1).map(PathBuf::from)
        } else {
            arg.to_str()?.strip_prefix("--config=").map(PathBuf::from)
        }
    })
}

// Git-style expansion: the longest key matching the leading words wins, a
// one-word key never hides a command, and an expansion is not expanded again.
fn expand_aliases(args: Vec<OsString>, aliases: &BTreeMap<String, String>) -> Vec<OsString> {
    let start = match args.get(1).and_then(|arg| arg.to_str()) {
        Some("--config") => 3,
        Some(arg) if arg.starts_with("--config=") => 2,
        _ => 1,
    }
    .min(args.len());
    let words: Vec<&str> = args[start..]
        .iter()
        .map_while(|arg| arg.to_str())
        .take_while(|arg| !arg.starts_with('-'))
        .collect();
    let best = aliases
        .iter()
        .map(|(key, value)| (key.split_whitespace().collect::<Vec<_>>(), value))
        .filter(|(key, _)| !key.is_empty() && words.starts_with(key))
        .filter(|(key, _)| key.len() > 1 || !COMMANDS.contains(&key[0]))
        .max_by_key(|(key, _)| key.len());
    let Some((key, expansion)) = best else {
        return args;
    };
    let expansion: Vec<OsString> = expansion.split_whitespace().map(Into::into).collect();
    let mut expanded = args[..start].to_vec();
    expanded.extend(splice(expansion, args[start + key.len()..].to_vec()));
    expanded
}

// An expansion with its own -- still takes URLs from the command line, so they
// go ahead of that --, and only one -- survives.
fn splice(mut expansion: Vec<OsString>, mut rest: Vec<OsString>) -> Vec<OsString> {
    let Some(separator) = expansion.iter().position(|arg| arg == "--") else {
        expansion.append(&mut rest);
        return expansion;
    };
    let passthrough = match rest.iter().position(|arg| arg == "--") {
        Some(index) => rest.drain(index..).skip(1).collect(),
        None => vec![],
    };
    let tail = expansion.split_off(separator);
    expansion.extend(rest);
    expansion.extend(tail);
    expansion.extend(passthrough);
    expansion
}

// A YouTube video ID can start with -, which clap would read as an option, so
// those become URLs. Anything after -- is left for yt-dlp.
fn protect_video_ids(args: Vec<OsString>) -> Vec<OsString> {
    let end = args
        .iter()
        .position(|arg| arg == "--")
        .unwrap_or(args.len());
    args.into_iter()
        .enumerate()
        .map(|(index, arg)| match arg.to_str() {
            Some(text) if index < end && is_dashed_video_id(text) => {
                format!("{VIDEO_URL}{text}").into()
            }
            _ => arg,
        })
        .collect()
}

fn is_dashed_video_id(arg: &str) -> bool {
    arg.len() == 11
        && arg.starts_with('-')
        && arg
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

// The playlist behind a YouTube URL, which may be a video's URL within it. A
// generated mix (RD...) has no playlist page, so it keeps its own URL.
fn playlist_url(url: &str) -> Option<String> {
    let (location, query) = url.split_once('?')?;
    let host = location.split_once("://")?.1.split('/').next()?;
    let youtube = ["youtube.com", "youtu.be"]
        .iter()
        .any(|domain| host == *domain || host.ends_with(&format!(".{domain}")));
    if !youtube {
        return None;
    }
    query
        .split('#')
        .next()?
        .split('&')
        .find_map(|parameter| parameter.strip_prefix("list="))
        .filter(|id| !id.is_empty() && !id.starts_with("RD"))
        .map(|id| format!("{PLAYLIST_URL}{id}"))
}

fn output_dir(dir: &Option<PathBuf>, settings: &Config) -> Result<PathBuf> {
    match dir {
        // An alias reaches here without the shell having expanded it.
        Some(dir) => config::expand_home(dir.clone()),
        None => Ok(settings.download_dir.clone()),
    }
}

// The yt-dlp arguments for each run: one for list, and one per kind for get.
fn invocations(action: &Action, settings: &Config, scratch: &Path) -> Result<Vec<Vec<OsString>>> {
    let (runs, target): (Vec<Vec<OsString>>, _) = match action {
        Action::Get {
            dir, lang, target, ..
        } => {
            let dir = output_dir(dir, settings)?;
            let kinds = kinds(action)?;
            let extract = extracts_audio(&kinds);
            let runs = kinds
                .into_iter()
                .filter(|kind| !(extract && *kind == Kind::Mp3))
                .map(|kind| {
                    let mut args = get_arguments(kind, &dir, lang, settings, scratch);
                    if extract && kind == Kind::Mp4 {
                        args.extend([
                            "--print-to-file".into(),
                            "after_move:filepath".into(),
                            scratch.join(VIDEOS).into(),
                        ]);
                    }
                    args
                })
                .collect();
            (runs, target)
        }
        Action::Config { .. } | Action::Examples => {
            unreachable!("config and examples run no yt-dlp command")
        }
        Action::List { text, target } => {
            let mut args = vec!["--flat-playlist".into()];
            if *text {
                args.extend(["--print".into(), LIST_TEMPLATE.into()]);
            } else {
                args.push("--dump-single-json".into());
            }
            (vec![args], target)
        }
    };
    let list = matches!(action, Action::List { .. });
    Ok(runs
        .into_iter()
        .map(|mut args| {
            args.extend(settings.extra_args.iter().map(Into::into));
            args.extend(target.passthrough.iter().map(Into::into));
            args.push("--".into());
            for url in &target.urls {
                let playlist = if list { playlist_url(url) } else { None };
                args.push(playlist.unwrap_or_else(|| url.clone()).into());
            }
            args
        })
        .collect())
}

fn get_arguments(
    kind: Kind,
    dir: &Path,
    lang: &Option<String>,
    settings: &Config,
    scratch: &Path,
) -> Vec<OsString> {
    // A transcript is converted from captions kept in scratch.
    let dir = if kind == Kind::Txt { scratch } else { dir };
    let mut args = vec![
        "--paths".into(),
        dir.into(),
        "--output".into(),
        (&settings.output_template).into(),
        "--no-playlist".into(),
    ];
    match kind {
        Kind::Mp4 => args.extend([
            "--merge-output-format".into(),
            "mp4".into(),
            "--remux-video".into(),
            "mp4".into(),
        ]),
        Kind::Mp3 => args.extend([
            "--extract-audio".into(),
            "--audio-format".into(),
            "mp3".into(),
        ]),
        Kind::Txt => args.extend([
            "--skip-download".into(),
            "--write-subs".into(),
            "--write-auto-subs".into(),
            "--sub-langs".into(),
            lang.as_deref().unwrap_or("en").into(),
            "--convert-subs".into(),
            "srt".into(),
        ]),
        Kind::All => unreachable!("all is split into its kinds"),
    }
    args
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings() -> Config {
        Config {
            yt_dlp_binary: "yt-dlp".into(),
            ffmpeg_binary: "ffmpeg".into(),
            download_dir: "/downloads".into(),
            output_template: "%(id)s.%(ext)s".into(),
            extra_args: vec!["--no-mtime".into()],
            aliases: BTreeMap::new(),
            env: BTreeMap::new(),
        }
    }

    fn runs(args: &[&str]) -> Result<Vec<Vec<String>>> {
        let cli = Cli::try_parse_from([&["ytd"], args].concat()).unwrap();
        Ok(
            invocations(&cli.command, &settings(), Path::new("/scratch"))?
                .into_iter()
                .map(|run| {
                    run.into_iter()
                        .map(|arg| arg.into_string().unwrap())
                        .collect()
                })
                .collect(),
        )
    }

    fn built(args: &[&str]) -> Vec<String> {
        let mut runs = runs(args).unwrap();
        assert_eq!(runs.len(), 1);
        runs.remove(0)
    }

    // The option that sets each run apart, such as --remux-video for mp4, or
    // --print-to-file for mp4 with the audio extracted from it.
    fn kinds_run(args: &[&str]) -> Vec<&'static str> {
        runs(args)
            .unwrap()
            .iter()
            .map(|run| {
                [
                    "--print-to-file",
                    "--remux-video",
                    "--extract-audio",
                    "--skip-download",
                ]
                .into_iter()
                .find(|option| run.iter().any(|arg| arg == option))
                .unwrap()
            })
            .collect()
    }

    fn expanded(args: &[&str], aliases: &[(&str, &str)]) -> Vec<String> {
        let args = [&["ytd"], args].concat().iter().map(Into::into).collect();
        let aliases = aliases
            .iter()
            .map(|(key, value)| (key.to_string(), value.to_string()))
            .collect();
        expand_aliases(args, &aliases)
            .into_iter()
            .skip(1)
            .map(|arg| arg.into_string().unwrap())
            .collect()
    }

    #[test]
    fn expands_alias_and_keeps_trailing_arguments() {
        let aliases = [("m", "get --audio")];
        assert_eq!(
            expanded(&["m", "u1", "--dir", "/d"], &aliases),
            ["get", "--audio", "u1", "--dir", "/d"]
        );
    }

    #[test]
    fn leaves_unmatched_arguments_alone() {
        let aliases = [("m", "get --audio")];
        assert_eq!(expanded(&[], &aliases), [""; 0]);
        assert_eq!(expanded(&["get", "m"], &aliases), ["get", "m"]);
        assert_eq!(expanded(&["--version"], &aliases), ["--version"]);
    }

    #[test]
    fn one_word_alias_never_hides_a_command() {
        for command in COMMANDS {
            assert_eq!(
                expanded(&[command, "u1"], &[(command, "x")]),
                [command, "u1"]
            );
        }
    }

    #[test]
    fn multi_word_alias_may_start_with_a_command() {
        let aliases = [("get  audio", "get --audio")];
        assert_eq!(
            expanded(&["get", "audio", "u1"], &aliases),
            ["get", "--audio", "u1"]
        );
        assert_eq!(expanded(&["get", "u1"], &aliases), ["get", "u1"]);
    }

    #[test]
    fn longest_alias_wins_and_flags_end_the_key() {
        let aliases = [("x", "get"), ("x y", "list")];
        assert_eq!(expanded(&["x", "y", "u1"], &aliases), ["list", "u1"]);
        assert_eq!(expanded(&["x", "u1"], &aliases), ["get", "u1"]);
        assert_eq!(expanded(&["x", "--", "y"], &aliases), ["get", "--", "y"]);
    }

    #[test]
    fn expansion_is_not_expanded_again() {
        let aliases = [("a", "b"), ("b", "get")];
        assert_eq!(expanded(&["a", "u1"], &aliases), ["b", "u1"]);
    }

    #[test]
    fn alias_may_follow_leading_config_option() {
        let aliases = [("m", "get")];
        assert_eq!(
            expanded(&["--config", "f", "m", "u1"], &aliases),
            ["--config", "f", "get", "u1"]
        );
        assert_eq!(
            expanded(&["--config=f", "m", "u1"], &aliases),
            ["--config=f", "get", "u1"]
        );
        assert_eq!(expanded(&["--config"], &aliases), ["--config"]);
    }

    #[test]
    fn urls_go_ahead_of_a_separator_in_the_expansion() {
        let aliases = [("hd", "get -- --format best")];
        assert_eq!(
            expanded(&["hd", "u1", "u2"], &aliases),
            ["get", "u1", "u2", "--", "--format", "best"]
        );
        assert_eq!(
            expanded(&["hd", "u1", "--", "-q"], &aliases),
            ["get", "u1", "--", "--format", "best", "-q"]
        );
    }

    fn protected(args: &[&str]) -> Vec<String> {
        protect_video_ids(args.iter().map(Into::into).collect())
            .into_iter()
            .map(|arg| arg.into_string().unwrap())
            .collect()
    }

    #[test]
    fn dashed_video_ids_become_urls() {
        assert_eq!(
            protected(&["ytd", "get", "-jAq6qRM4nk", "--a_b-c_d-e"]),
            [
                "ytd",
                "get",
                "https://www.youtube.com/watch?v=-jAq6qRM4nk",
                "https://www.youtube.com/watch?v=--a_b-c_d-e"
            ]
        );
    }

    #[test]
    fn other_arguments_are_not_treated_as_video_ids() {
        for args in [
            &["ytd", "get", "--audio", "--dir", "/d", "V0pxDS3dpWg"][..],
            &["ytd", "get", "-abcdefghi"],
            &["ytd", "get", "-abcdefghijk"],
            &["ytd", "get", "-abcdefghi!"],
            &["ytd", "get", "u1", "--", "-jAq6qRM4nk"],
        ] {
            assert_eq!(protected(args), args);
        }
    }

    #[test]
    fn extracts_playlist_from_youtube_urls() {
        let expected = Some(format!("{PLAYLIST_URL}PLabc-d_e"));
        for url in [
            "https://www.youtube.com/watch?v=x1&list=PLabc-d_e&pp=y",
            "https://www.youtube.com/watch?list=PLabc-d_e",
            "https://www.youtube.com/playlist?list=PLabc-d_e",
            "https://music.youtube.com/watch?v=x1&list=PLabc-d_e#top",
            "https://youtu.be/x1?list=PLabc-d_e",
            "http://m.youtube.com/watch?v=x1&list=PLabc-d_e",
        ] {
            assert_eq!(playlist_url(url), expected, "{url}");
        }
    }

    #[test]
    fn leaves_urls_without_a_youtube_playlist_alone() {
        for url in [
            "PLabc-d_e",
            "https://www.youtube.com/watch?v=x1",
            "https://www.youtube.com/watch?v=x1&list=",
            "https://www.youtube.com/watch?v=x1&list=RDx1",
            "https://www.youtube.com/watch?v=x1&playlist=PLa",
            "https://www.youtube.com/@channel",
            "https://example.com/watch?list=PLa",
            "https://notyoutube.com/watch?list=PLa",
        ] {
            assert_eq!(playlist_url(url), None, "{url}");
        }
    }

    #[test]
    fn only_list_extracts_the_playlist() {
        let url = "https://www.youtube.com/watch?v=x1&list=PLa";
        assert_eq!(built(&["get", url]).last().unwrap(), url);
        assert_eq!(
            built(&["list", url]).last().unwrap(),
            "https://www.youtube.com/playlist?list=PLa"
        );
    }

    #[test]
    fn missing_config_explains_how_to_create_one() {
        let message = missing_config(Path::new("/x/etc/ytd.toml"));
        assert!(message.starts_with("no configuration file at /x/etc/ytd.toml\n"));
        assert!(message.contains("  mkdir -p \"/x/etc\"\n"));
        assert!(message.contains("  ytd config init > \"/x/etc/ytd.toml\"\n"));
        assert!(message.contains("Usage: ytd"));
        assert!(!missing_config(Path::new("ytd.toml")).contains("mkdir"));
    }

    #[test]
    fn finds_config_argument_before_parsing() {
        let found = |args: &[&str]| {
            let args: Vec<OsString> = [&["ytd"], args].concat().iter().map(Into::into).collect();
            config_argument(&args)
        };
        assert_eq!(found(&["--config", "f", "get"]), Some("f".into()));
        assert_eq!(found(&["get", "u1", "--config=f"]), Some("f".into()));
        assert_eq!(found(&["get", "u1"]), None);
        assert_eq!(found(&["--config"]), None);
        assert_eq!(found(&["get", "u1", "--", "--config", "f"]), None);
    }

    #[test]
    fn expands_home_in_dir_option() {
        let args = built(&["get", "--dir", "~/Music", "u1"]);
        assert_eq!(
            args[1],
            dirs::home_dir()
                .unwrap()
                .join("Music")
                .display()
                .to_string()
        );
    }

    #[test]
    fn get_uses_configured_settings() {
        assert_eq!(
            built(&["get", "https://example.com/a"]),
            [
                "--paths",
                "/downloads",
                "--output",
                "%(id)s.%(ext)s",
                "--no-playlist",
                "--merge-output-format",
                "mp4",
                "--remux-video",
                "mp4",
                "--no-mtime",
                "--",
                "https://example.com/a"
            ]
        );
    }

    #[test]
    fn get_options_override_and_extend_settings() {
        assert_eq!(
            built(&["get", "--dir", "/music", "--audio", "u1", "u2", "--", "-q"]),
            [
                "--paths",
                "/music",
                "--output",
                "%(id)s.%(ext)s",
                "--no-playlist",
                "--extract-audio",
                "--audio-format",
                "mp3",
                "--no-mtime",
                "-q",
                "--",
                "u1",
                "u2"
            ]
        );
    }

    #[test]
    fn list_defaults_to_json_without_download_options() {
        assert_eq!(
            built(&["list", "u1", "--", "-q"]),
            [
                "--flat-playlist",
                "--dump-single-json",
                "--no-mtime",
                "-q",
                "--",
                "u1"
            ]
        );
    }

    #[test]
    fn get_transcript_fetches_captions_into_scratch_without_the_video() {
        assert_eq!(
            built(&[
                "get",
                "--transcript",
                "--lang",
                "fr",
                "--dir",
                "/d",
                "u1",
                "--",
                "-q"
            ]),
            [
                "--paths",
                "/scratch",
                "--output",
                "%(id)s.%(ext)s",
                "--no-playlist",
                "--skip-download",
                "--write-subs",
                "--write-auto-subs",
                "--sub-langs",
                "fr",
                "--convert-subs",
                "srt",
                "--no-mtime",
                "-q",
                "--",
                "u1"
            ]
        );
        assert!(built(&["get", "--transcript", "u1"]).contains(&"en".to_owned()));
    }

    #[test]
    fn get_without_transcript_requests_no_captions() {
        assert!(!built(&["get", "u1"]).contains(&"--write-subs".to_owned()));
    }

    #[test]
    fn transcript_options_are_checked() {
        assert!(Cli::try_parse_from(["ytd", "list", "--transcript", "u1"]).is_err());
        assert!(Cli::try_parse_from(["ytd", "list", "--type", "mp3", "u1"]).is_err());
        assert!(Cli::try_parse_from(["ytd", "get", "--type", "mkv", "u1"]).is_err());
        assert!(runs(&["get", "--lang", "fr", "u1"]).is_err());
        assert!(runs(&["get", "--type", "mp3", "--lang", "fr", "u1"]).is_err());
        assert!(runs(&["get", "--type", "txt", "--lang", "fr", "u1"]).is_ok());
    }

    #[test]
    fn video_run_lists_its_files_when_the_audio_is_extracted() {
        let run = &runs(&["get", "--type", "mp4,mp3", "u1"]).unwrap()[0];
        let at = run.iter().position(|arg| arg == "--print-to-file").unwrap();
        assert_eq!(run[at + 1], "after_move:filepath");
        assert_eq!(run[at + 2], "/scratch/videos");
        assert!(!run.contains(&"--extract-audio".into()));
    }

    #[test]
    fn type_chooses_what_get_saves() {
        let video = "--remux-video";
        let both = "--print-to-file";
        let audio = "--extract-audio";
        let text = "--skip-download";
        assert_eq!(kinds_run(&["get", "u1"]), [video]);
        assert_eq!(kinds_run(&["get", "--type", "mp3", "u1"]), [audio]);
        assert_eq!(kinds_run(&["get", "--type=txt", "u1"]), [text]);
        assert_eq!(
            kinds_run(&["get", "--type", "txt,mp4", "u1"]),
            [video, text]
        );
        assert_eq!(
            kinds_run(&["get", "--type", "mp3", "--type", "mp4", "u1"]),
            [both]
        );
        assert_eq!(kinds_run(&["get", "--type", "all", "u1"]), [both, text]);
        assert_eq!(kinds_run(&["get", "--type", "all,mp3", "u1"]), [both, text]);
        assert_eq!(
            kinds_run(&["get", "--audio", "--transcript", "u1"]),
            [audio, text]
        );
        assert_eq!(
            kinds_run(&["get", "--type", "mp4", "--audio", "u1"]),
            [both]
        );
        assert_eq!(kinds_run(&["get", "--video", "u1"]), [video]);
        assert_eq!(kinds_run(&["get", "--video", "--audio", "u1"]), [both]);
        assert_eq!(
            kinds_run(&["get", "--video", "--type", "txt", "u1"]),
            [video, text]
        );
    }

    #[test]
    fn each_run_downloads_every_url_with_the_passthrough() {
        for run in runs(&[
            "get", "--type", "all", "--dir", "/d", "u1", "u2", "--", "-q",
        ])
        .unwrap()
        {
            assert!(run.ends_with(&["-q".into(), "--".into(), "u1".into(), "u2".into()]));
            assert_eq!(
                run[1],
                if run.contains(&"--skip-download".into()) {
                    "/scratch"
                } else {
                    "/d"
                }
            );
        }
    }

    #[test]
    fn list_text_prints_a_line_per_video() {
        assert_eq!(
            built(&["list", "--text", "u1"]),
            [
                "--flat-playlist",
                "--print",
                "%(title)s [%(id)s]",
                "--no-mtime",
                "--",
                "u1"
            ]
        );
    }

    #[test]
    fn requires_a_command_and_url() {
        for args in [
            &["ytd"][..],
            &["ytd", "u1"],
            &["ytd", "get"],
            &["ytd", "get", "--", "-q"],
            &["ytd", "list"],
        ] {
            assert!(Cli::try_parse_from(args).is_err());
        }
    }

    #[test]
    fn config_defaults_to_print() {
        let parsed = |args: &[&str]| match Cli::try_parse_from(args).unwrap().command {
            Action::Config { command: None } => "none",
            Action::Config {
                command: Some(ConfigAction::Print),
            } => "print",
            Action::Config {
                command: Some(ConfigAction::Init),
            } => "init",
            Action::Config {
                command: Some(ConfigAction::Edit),
            } => "edit",
            _ => "other",
        };
        assert_eq!(parsed(&["ytd", "config"]), "none");
        assert_eq!(parsed(&["ytd", "config", "print"]), "print");
        assert_eq!(parsed(&["ytd", "config", "init"]), "init");
        assert_eq!(parsed(&["ytd", "config", "edit"]), "edit");
        assert!(Cli::try_parse_from(["ytd", "config", "show"]).is_err());
        assert!(Cli::try_parse_from(["ytd", "init"]).is_err());
    }

    // Every example has to parse, so that none of them goes stale.
    #[test]
    fn examples_are_valid_get_commands() {
        let mut count = 0;
        for line in EXAMPLES.lines().filter(|line| line.starts_with("  ytd ")) {
            let words: Vec<String> = line
                .split_whitespace()
                .map(|word| word.trim_matches('\'').to_string())
                .collect();
            let cli = Cli::try_parse_from(protect_video_ids(
                words.iter().map(OsString::from).collect(),
            ))
            .unwrap_or_else(|error| panic!("{line}: {error}"));
            assert!(matches!(cli.command, Action::Get { .. }), "{line}");
            kinds(&cli.command).unwrap_or_else(|error| panic!("{line}: {error}"));
            count += 1;
        }
        assert!(count > 10);
    }

    #[test]
    fn show_config_heads_the_contents_with_the_path() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ytd.toml");
        fs::write(&path, b"extra_args = [] # \xe9").unwrap();
        let mut expected = format!("# {}\n\n", path.display()).into_bytes();
        expected.extend_from_slice(b"extra_args = [] # \xe9\n");
        assert_eq!(show_config(&path).unwrap(), expected);
    }

    #[cfg(unix)]
    fn write_program(path: &Path, mode: u32) {
        use std::os::unix::fs::PermissionsExt;
        fs::write(path, "").unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn editor_must_be_executable() {
        let dir = tempfile::tempdir().unwrap();
        write_program(&dir.path().join("vim"), 0o644);
        write_program(&dir.path().join("vi"), 0o755);
        let path = Some(dir.path().as_os_str().to_owned());
        assert_eq!(editor(None, None, path).unwrap(), ["vi"]);
        let vim = dir.path().join("vim");
        let error = editor(Some(vim.as_os_str().to_owned()), None, None).unwrap_err();
        assert!(error.to_string().starts_with("editor not found: VISUAL"));
    }

    #[cfg(unix)]
    #[test]
    fn without_path_editors_come_from_the_default_path() {
        assert!(found("sh", None));
        assert!(!found("no-such-editor", None));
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
        assert_eq!(chosen(Some(""), Some(""), &all).unwrap(), ["vim"]);
        assert_eq!(chosen(None, None, &["vi"]).unwrap(), ["vi"]);
    }

    #[cfg(unix)]
    #[test]
    fn editor_set_but_not_found_is_an_error() {
        let error = chosen(Some("ed"), Some("nano"), &["nano", "vi"]).unwrap_err();
        assert_eq!(error.to_string(), "editor not found: VISUAL is \"ed\"");
        let error = chosen(Some("  "), Some("vim"), &["vi"]).unwrap_err();
        assert_eq!(error.to_string(), "editor not found: EDITOR is \"vim\"");
        let error = chosen(None, None, &[]).unwrap_err();
        assert!(error.to_string().starts_with("no editor found"));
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
    fn command_word_skips_the_config_option() {
        let word = |args: &[&str]| {
            let args: Vec<OsString> = args.iter().map(OsString::from).collect();
            command_word(&args).map(String::from)
        };
        assert_eq!(word(&["ytd", "config", "show"]).as_deref(), Some("config"));
        assert_eq!(
            word(&["ytd", "--config", "x.toml", "examples"]).as_deref(),
            Some("examples")
        );
        assert_eq!(
            word(&["ytd", "--config=x.toml", "get"]).as_deref(),
            Some("get")
        );
        assert_eq!(word(&["ytd", "--config", "x.toml"]), None);
    }

    #[test]
    fn list_has_no_download_options() {
        assert!(Cli::try_parse_from(["ytd", "list", "--audio", "u1"]).is_err());
        assert!(Cli::try_parse_from(["ytd", "list", "--lang", "en", "u1"]).is_err());
    }
}
