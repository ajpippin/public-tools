use anyhow::{Context, Result, bail};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use tools_common::config::expand_home;

pub const STARTER: &str = "# ytd configuration. Uncomment and edit values to override defaults.\n\
# A variable under [env] is used only if it is not already set in the environment.\n\
# yt_dlp_binary = \"yt-dlp\"\n\
# ffmpeg_binary = \"ffmpeg\"\n\
# download_dir = \"~/Downloads\"\n\
# output_template = \"%(title)s [%(id)s].%(ext)s\"\n\
# cookies_from_browser = \"chrome\"\n\
# extra_args = []\n\
# [aliases]\n\
# music = \"get --audio --dir ~/Music\"\n\
# [env]\n\
# HTTPS_PROXY = \"http://proxy.example.com:8080\"\n";

#[derive(Clone, Debug)]
pub struct Config {
    pub yt_dlp_binary: String,
    pub ffmpeg_binary: String,
    pub download_dir: PathBuf,
    pub output_template: String,
    pub cookies_from_browser: String,
    pub extra_args: Vec<String>,
    pub aliases: BTreeMap<String, String>,
    pub env: BTreeMap<String, String>,
}

pub fn default_path() -> Result<PathBuf> {
    tools_common::config::default_path("YTD_CONFIG", "ytd.toml")
}

pub fn defaults() -> Config {
    Config {
        yt_dlp_binary: "yt-dlp".into(),
        ffmpeg_binary: "ffmpeg".into(),
        download_dir: dirs::home_dir().unwrap_or_default().join("Downloads"),
        output_template: "%(title)s [%(id)s].%(ext)s".into(),
        cookies_from_browser: "chrome".into(),
        extra_args: vec![],
        aliases: BTreeMap::new(),
        env: BTreeMap::new(),
    }
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct ConfigFile {
    yt_dlp_binary: Option<String>,
    ffmpeg_binary: Option<String>,
    download_dir: Option<PathBuf>,
    output_template: Option<String>,
    cookies_from_browser: Option<String>,
    extra_args: Option<Vec<String>>,
    aliases: Option<BTreeMap<String, String>>,
    env: Option<BTreeMap<String, String>>,
}

pub fn load(path: &Path) -> Result<Config> {
    let text = fs::read_to_string(path).with_context(|| format!("read config {:?}", path))?;
    let file: ConfigFile =
        toml::from_str(&text).with_context(|| format!("parse config {:?}", path))?;
    let defaults = defaults();
    let mut settings = Config {
        yt_dlp_binary: file.yt_dlp_binary.unwrap_or(defaults.yt_dlp_binary),
        ffmpeg_binary: file.ffmpeg_binary.unwrap_or(defaults.ffmpeg_binary),
        download_dir: file.download_dir.unwrap_or(defaults.download_dir),
        output_template: file.output_template.unwrap_or(defaults.output_template),
        cookies_from_browser: file
            .cookies_from_browser
            .unwrap_or(defaults.cookies_from_browser),
        extra_args: file.extra_args.unwrap_or(defaults.extra_args),
        aliases: file.aliases.unwrap_or(defaults.aliases),
        env: file.env.unwrap_or(defaults.env),
    };
    for (name, value) in [
        ("yt_dlp_binary", &settings.yt_dlp_binary),
        ("ffmpeg_binary", &settings.ffmpeg_binary),
        ("output_template", &settings.output_template),
        ("cookies_from_browser", &settings.cookies_from_browser),
    ] {
        if value.trim().is_empty() {
            bail!("config {:?} has an empty {name}", path);
        }
    }
    if settings.download_dir.as_os_str().is_empty() {
        bail!("config {:?} has an empty download_dir", path);
    }
    for (name, value) in &settings.env {
        if name.is_empty() || name.contains(['=', '\0']) || value.contains('\0') {
            bail!(
                "config {:?} has invalid environment variable {name:?}",
                path
            );
        }
    }
    settings.download_dir = expand_home(settings.download_dir).context("expand download_dir")?;
    Ok(settings)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_config(text: &str) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        fs::write(&path, text).unwrap();
        (dir, path)
    }

    fn load_error(text: &str) -> String {
        let (_dir, path) = write_config(text);
        load(&path).unwrap_err().to_string()
    }

    #[test]
    fn empty_config_uses_defaults() {
        let (_dir, path) = write_config("");
        let config = load(&path).unwrap();
        assert_eq!(config.yt_dlp_binary, "yt-dlp");
        assert!(config.download_dir.ends_with("Downloads"));
        assert_eq!(config.output_template, defaults().output_template);
        assert_eq!(config.cookies_from_browser, "chrome");
        assert!(config.aliases.is_empty());
        assert!(config.env.is_empty());
    }

    #[test]
    fn reports_missing_config() {
        let dir = tempfile::tempdir().unwrap();
        let error = load(&dir.path().join("missing.toml")).unwrap_err();
        assert!(error.to_string().starts_with("read config"));
    }

    #[test]
    fn loads_and_expands_config() {
        let (_dir, path) = write_config(
            "yt_dlp_binary = \"/opt/yt-dlp\"\ndownload_dir = \"~/video\"\noutput_template = \"%(id)s\"\ncookies_from_browser = \"chrome:Profile 1\"\nextra_args = [\"--no-mtime\"]\n[aliases]\nm = \"get --audio\"\n[env]\nA = \"1\"\nB = \"\"\n",
        );
        let config = load(&path).unwrap();
        assert_eq!(config.yt_dlp_binary, "/opt/yt-dlp");
        assert_eq!(config.download_dir, dirs::home_dir().unwrap().join("video"));
        assert_eq!(config.output_template, "%(id)s");
        assert_eq!(config.cookies_from_browser, "chrome:Profile 1");
        assert_eq!(config.extra_args, ["--no-mtime"]);
        assert_eq!(config.aliases["m"], "get --audio");
        assert_eq!(
            config.env,
            BTreeMap::from([("A".into(), "1".into()), ("B".into(), String::new())])
        );
    }

    #[test]
    fn rejects_empty_settings() {
        assert!(load_error("yt_dlp_binary = ' '\n").ends_with("has an empty yt_dlp_binary"));
        assert!(load_error("ffmpeg_binary = ''\n").ends_with("has an empty ffmpeg_binary"));
        assert!(load_error("download_dir = ''\n").ends_with("has an empty download_dir"));
        assert!(load_error("output_template = ' '\n").ends_with("has an empty output_template"));
        assert!(
            load_error("cookies_from_browser = ''\n")
                .ends_with("has an empty cookies_from_browser")
        );
    }

    #[test]
    fn rejects_invalid_files() {
        assert!(load_error("download_dir = [\n").starts_with("parse config"));
        assert!(load_error("unknown = 1\n").starts_with("parse config"));
        assert!(load_error("[env]\nA = 1\n").starts_with("parse config"));
    }

    #[test]
    fn rejects_invalid_environment_variables() {
        let invalid = "invalid environment variable";
        assert!(load_error("[env]\n\"A=B\" = \"1\"\n").contains(invalid));
        assert!(load_error("[env]\n\"\" = \"1\"\n").contains(invalid));
        assert!(load_error("[env]\nA = \"\\u0000\"\n").contains(invalid));
    }

    #[test]
    fn starter_config_is_all_comments_and_matches_defaults_when_uncommented() {
        assert!(STARTER.lines().all(|line| line.starts_with('#')));
        let uncommented: String = STARTER
            .lines()
            .skip(2)
            .map(|line| format!("{}\n", line.strip_prefix("# ").unwrap()))
            .collect();
        let (_dir, path) = write_config(&uncommented);
        let config = load(&path).unwrap();
        let expected = defaults();
        assert_eq!(config.yt_dlp_binary, expected.yt_dlp_binary);
        assert_eq!(config.ffmpeg_binary, expected.ffmpeg_binary);
        assert_eq!(config.download_dir, expected.download_dir);
        assert_eq!(config.output_template, expected.output_template);
        assert_eq!(config.cookies_from_browser, expected.cookies_from_browser);
        assert_eq!(config.extra_args, expected.extra_args);
        assert_eq!(config.aliases.len(), 1);
        assert_eq!(config.env.len(), 1);
    }
}
