//! Finding and showing a tool's configuration file.

use anyhow::{Context, Result, bail};
use std::env;
use std::ffi::OsString;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// The configuration file named `file`, such as `topic.yaml`: the path in the
/// `env_var` environment variable when that is set and not empty, otherwise
/// the first that exists of `$XDG_CONFIG_HOME/tools`, `~/.config/tools`,
/// `$XDG_CONFIG_HOME` and `~/.config`, or the first of them when none does.
pub fn default_path(env_var: &str, file: &str) -> Result<PathBuf> {
    if let Some(path) = env::var_os(env_var).filter(|value| !value.is_empty()) {
        return Ok(path.into());
    }
    path_in(file, env::var_os("XDG_CONFIG_HOME"), dirs::home_dir())
}

fn path_in(
    file: &str,
    xdg_config_home: Option<OsString>,
    home: Option<PathBuf>,
) -> Result<PathBuf> {
    // The XDG specification says to ignore a relative XDG_CONFIG_HOME.
    let xdg = xdg_config_home
        .map(PathBuf::from)
        .filter(|path| path.is_absolute());
    let bases: Vec<PathBuf> = [xdg, home.map(|home| home.join(".config"))]
        .into_iter()
        .flatten()
        .collect();
    if bases.is_empty() {
        bail!("cannot determine home directory");
    }
    let mut paths: Vec<PathBuf> = bases
        .iter()
        .map(|base| base.join("tools").join(file))
        .collect();
    paths.extend(bases.iter().map(|base| base.join(file)));
    let found = paths.iter().position(|path| path.exists()).unwrap_or(0);
    Ok(paths.swap_remove(found))
}

/// The `--config FILE` or `--config=FILE` value, if given before any `--`.
/// Tools whose aliases are in the configuration need it before clap runs.
pub fn config_argument(args: &[OsString]) -> Option<PathBuf> {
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

/// A path with a leading `~` or `~/` replaced by the home directory.
pub fn expand_home(path: PathBuf) -> Result<PathBuf> {
    let text = path.to_string_lossy();
    if text == "~" {
        return dirs::home_dir().context("cannot determine home directory");
    }
    if let Some(rest) = text.strip_prefix("~/").or_else(|| text.strip_prefix("~\\")) {
        return Ok(dirs::home_dir()
            .context("cannot determine home directory")?
            .join(rest));
    }
    Ok(path)
}

/// The file's path as a `# path` line, a blank line, then its contents as they
/// are, so that a file that isn't UTF-8 still shows, ending with a newline.
pub fn show(path: &Path) -> Result<Vec<u8>> {
    let contents = fs::read(path).with_context(|| format!("read config {:?}", path))?;
    let mut shown = format!("# {}\n\n", path.display()).into_bytes();
    shown.extend_from_slice(&contents);
    if contents.last().is_some_and(|byte| *byte != b'\n') {
        shown.push(b'\n');
    }
    Ok(shown)
}

/// `config print`: writes [`show`]'s output for `path` to stdout.
pub fn print(path: &Path) -> Result<()> {
    io::stdout()
        .write_all(&show(path)?)
        .context("write to stdout")
}

/// What `config init` says when it has created `path`, or found it already
/// there.
pub fn init_message(created: bool, path: &Path) -> String {
    if created {
        format!("Created configuration: {}", path.display())
    } else {
        format!("Configuration already exists: {}", path.display())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_lookup_prefers_tools_directories_and_xdg() {
        let dir = tempfile::tempdir().unwrap();
        let xdg = dir.path().join("xdg");
        let home = dir.path().join("home");
        let path = |xdg: Option<&Path>| {
            path_in(
                "tool.yaml",
                xdg.map(|xdg| xdg.as_os_str().into()),
                Some(home.clone()),
            )
            .unwrap()
        };
        assert_eq!(path(Some(&xdg)), xdg.join("tools/tool.yaml"));
        assert_eq!(path(None), home.join(".config/tools/tool.yaml"));
        for value in ["", "relative"] {
            assert_eq!(
                path_in("tool.yaml", Some(value.into()), Some(home.clone())).unwrap(),
                home.join(".config/tools/tool.yaml")
            );
        }
        // Each file created outranks the ones before it.
        for expected in [
            home.join(".config/tool.yaml"),
            xdg.join("tool.yaml"),
            home.join(".config/tools/tool.yaml"),
            xdg.join("tools/tool.yaml"),
        ] {
            fs::create_dir_all(expected.parent().unwrap()).unwrap();
            fs::write(&expected, "").unwrap();
            assert_eq!(path(Some(&xdg)), expected);
        }
        assert_eq!(path(None), home.join(".config/tools/tool.yaml"));
        assert!(path_in("tool.yaml", None, None).is_err());
        assert_eq!(
            path_in("tool.yaml", Some(xdg.as_os_str().into()), None).unwrap(),
            xdg.join("tools/tool.yaml")
        );
    }

    #[test]
    fn default_path_prefers_a_set_env_var() {
        // A variable and file name of this test's own, so that no other test
        // or real configuration can interfere.
        const VAR: &str = "TOOLS_COMMON_TEST_CONFIG";
        const FILE: &str = "tools-common-test.yaml";
        // SAFETY: no other test reads or writes this variable.
        unsafe { env::set_var(VAR, "/somewhere/else.yaml") };
        assert_eq!(
            default_path(VAR, FILE).unwrap(),
            PathBuf::from("/somewhere/else.yaml")
        );
        // Empty or unset, the variable is ignored and the lookup decides. No
        // such file exists, so that is the first candidate.
        for set in [true, false] {
            unsafe {
                if set {
                    env::set_var(VAR, "");
                } else {
                    env::remove_var(VAR);
                }
            }
            let path = default_path(VAR, FILE).unwrap();
            assert!(path.ends_with(Path::new("tools").join(FILE)), "{path:?}");
        }
    }

    fn args(values: &[&str]) -> Vec<OsString> {
        values.iter().map(OsString::from).collect()
    }

    #[test]
    fn finds_config_argument_in_either_form() {
        assert_eq!(
            config_argument(&args(&["tool", "--config", "a.yaml", "list"])),
            Some("a.yaml".into())
        );
        assert_eq!(
            config_argument(&args(&["tool", "--no-pager", "--config=b.yaml", "list"])),
            Some("b.yaml".into())
        );
        assert_eq!(config_argument(&args(&["tool", "list"])), None);
        assert_eq!(config_argument(&args(&["tool", "--config"])), None);
        assert_eq!(
            config_argument(&args(&["tool", "get", "u", "--", "--config", "x"])),
            None
        );
    }

    #[test]
    fn expands_home() {
        let home = dirs::home_dir().unwrap();
        assert_eq!(expand_home("~".into()).unwrap(), home);
        assert_eq!(expand_home("~/t".into()).unwrap(), home.join("t"));
        assert_eq!(expand_home("/a/~".into()).unwrap(), PathBuf::from("/a/~"));
        assert_eq!(expand_home("~user".into()).unwrap(), PathBuf::from("~user"));
    }

    #[test]
    fn show_heads_the_contents_with_the_path() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tool.yaml");
        fs::write(&path, b"key: x # \xe9").unwrap();
        let mut expected = format!("# {}\n\n", path.display()).into_bytes();
        expected.extend_from_slice(b"key: x # \xe9\n");
        assert_eq!(show(&path).unwrap(), expected);
        fs::write(&path, "").unwrap();
        assert_eq!(
            show(&path).unwrap(),
            format!("# {}\n\n", path.display()).into_bytes()
        );
        assert!(show(&dir.path().join("missing")).is_err());
        assert!(print(&dir.path().join("missing")).is_err());
    }

    #[test]
    fn init_message_says_whether_the_file_was_created() {
        let path = Path::new("/x/tool.yaml");
        assert_eq!(
            init_message(true, path),
            "Created configuration: /x/tool.yaml"
        );
        assert_eq!(
            init_message(false, path),
            "Configuration already exists: /x/tool.yaml"
        );
    }
}
