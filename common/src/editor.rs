//! Choosing and running the user's editor.

use anyhow::{Context, Result, bail};
use std::env;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::Path;
use std::process::Command;

/// Opens `path` in the editor that [`choose`] picks from the environment, and
/// waits for it.
pub fn edit(path: &Path) -> Result<()> {
    let mut editor = choose(
        env::var_os("VISUAL"),
        env::var_os("EDITOR"),
        env::var_os("PATH"),
    )?;
    let program = editor.remove(0);
    let status = Command::new(&program)
        .args(editor)
        .arg(path)
        .status()
        .with_context(|| format!("run editor {program}"))?;
    if !status.success() {
        bail!("editor {program} failed: {status}");
    }
    Ok(())
}

/// The program and arguments from `$VISUAL`, or else `$EDITOR`, or else vim or
/// vi, searched for on `path`. A variable that is set but can't be used is an
/// error rather than skipped, so that the editor someone chose is never
/// silently replaced.
pub fn choose(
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
        let words = words(text);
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
fn words(text: &str) -> Vec<String> {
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

fn found(program: &str, path: Option<&OsStr>) -> bool {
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

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn write_program(path: &Path, mode: u32) {
        use std::os::unix::fs::PermissionsExt;
        fs::write(path, "").unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }

    fn chosen(
        visual: Option<&str>,
        editor_var: Option<&str>,
        programs: &[&str],
    ) -> Result<Vec<String>> {
        let dir = tempfile::tempdir().unwrap();
        for program in programs {
            write_program(&dir.path().join(program), 0o755);
        }
        choose(
            visual.map(OsString::from),
            editor_var.map(OsString::from),
            Some(dir.path().as_os_str().to_owned()),
        )
    }

    #[test]
    fn prefers_visual_then_editor_then_vim_then_vi() {
        let all = ["ed", "nano", "vim", "vi"];
        assert_eq!(
            chosen(Some("ed -p x"), Some("nano"), &all).unwrap(),
            ["ed", "-p", "x"]
        );
        assert_eq!(chosen(None, Some("nano"), &all).unwrap(), ["nano"]);
        assert_eq!(chosen(Some(""), Some(" "), &all).unwrap(), ["vim"]);
        assert_eq!(chosen(None, None, &["vi"]).unwrap(), ["vi"]);
    }

    #[test]
    fn set_but_not_found_is_an_error() {
        let error = chosen(Some("ed"), Some("nano"), &["nano", "vi"]).unwrap_err();
        assert_eq!(error.to_string(), "editor not found: VISUAL is \"ed\"");
        let error = chosen(None, Some("vim"), &["vi"]).unwrap_err();
        assert_eq!(error.to_string(), "editor not found: EDITOR is \"vim\"");
        let error = chosen(None, None, &[]).unwrap_err();
        assert!(error.to_string().starts_with("no editor found"));
    }

    #[test]
    fn must_be_executable() {
        let dir = tempfile::tempdir().unwrap();
        write_program(&dir.path().join("vim"), 0o644);
        write_program(&dir.path().join("vi"), 0o755);
        let path = Some(dir.path().as_os_str().to_owned());
        assert_eq!(choose(None, None, path).unwrap(), ["vi"]);
        let vim = dir.path().join("vim");
        let error = choose(Some(vim.as_os_str().to_owned()), None, None).unwrap_err();
        assert!(error.to_string().starts_with("editor not found: VISUAL"));
    }

    #[test]
    fn without_path_editors_come_from_the_default_path() {
        assert!(found("sh", None));
        assert!(!found("no-such-editor", None));
    }

    #[test]
    fn rejects_a_value_that_is_not_utf8() {
        use std::os::unix::ffi::OsStringExt;
        let error = choose(Some(OsString::from_vec(vec![0xff])), None, None).unwrap_err();
        assert!(error.to_string().starts_with("VISUAL is not valid UTF-8"));
    }

    #[test]
    fn path_may_contain_spaces() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("My Editor");
        write_program(&program, 0o755);
        let text = program.to_str().unwrap();
        assert_eq!(
            choose(Some(text.into()), None, None).unwrap(),
            [text.to_string()]
        );
    }

    #[test]
    fn words_expand_a_leading_tilde() {
        let home = dirs::home_dir().unwrap();
        assert_eq!(
            words("~/bin/no-such-editor -w"),
            [
                home.join("bin/no-such-editor")
                    .to_string_lossy()
                    .into_owned(),
                "-w".to_string()
            ]
        );
        assert_eq!(words("ed ~/x"), ["ed", "~/x"]);
    }

    #[test]
    fn edit_runs_the_editor_and_reports_its_failure() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("file");
        fs::write(&file, "").unwrap();
        // SAFETY: no other test in this crate reads these variables.
        unsafe {
            env::set_var("VISUAL", "true");
            env::remove_var("EDITOR");
        }
        edit(&file).unwrap();
        unsafe { env::set_var("VISUAL", "false") };
        let error = edit(&file).unwrap_err().to_string();
        assert!(error.starts_with("editor false failed"), "{error}");
    }
}
