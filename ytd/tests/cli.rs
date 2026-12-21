use assert_cmd::Command;
use predicates::prelude::*;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

struct Fixture {
    dir: tempfile::TempDir,
    config: PathBuf,
}

// A fake yt-dlp that appends its arguments to a record of every run, records its
// environment, writes FAKE_SRT as a subtitle file under its --paths directory
// when it is fetching captions, and exits with FAKE_EXIT. Given --print-to-file,
// it saves an empty video and lists it in that file.
const YT_DLP: &str = r#"#!/bin/sh
printf '%s\n' "$@" >> "$0.args"
env > "$0.env"
case " $* " in *' --skip-download '*) if [ -n "$FAKE_SRT" ]; then printf '%s' "$FAKE_SRT" > "$2/Title [id].en.srt"; fi;; esac
previous=
for arg; do
  if [ "$previous" = after_move:filepath ]; then
    mkdir -p "$2"
    : > "$2/Title [id].mp4"
    printf '%s\n' "$2/Title [id].mp4" >> "$arg"
  fi
  previous=$arg
done
exit "${FAKE_EXIT:-0}"
"#;

// A fake ffmpeg that records its arguments, writes an empty file at its last
// argument, and exits with FAKE_FFMPEG_EXIT.
const FFMPEG: &str = r#"#!/bin/sh
printf '%s\n' "$@" > "$0.args"
for arg; do last=$arg; done
: > "$last"
exit "${FAKE_FFMPEG_EXIT:-0}"
"#;

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let binary = dir.path().join("yt-dlp");
    let ffmpeg = dir.path().join("ffmpeg");
    for (path, script) in [(&binary, YT_DLP), (&ffmpeg, FFMPEG)] {
        std::fs::write(path, script).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let config = dir.path().join("config.toml");
    std::fs::write(
        &config,
        format!(
            "yt_dlp_binary = \"{}\"\nffmpeg_binary = \"{}\"\ndownload_dir = \"/downloads\"\noutput_template = \"%(id)s\"\n",
            binary.display(),
            ffmpeg.display()
        ),
    )
    .unwrap();
    Fixture { dir, config }
}

fn ytd(home: &Path) -> Command {
    let mut command = Command::cargo_bin("ytd").unwrap();
    command
        .env("HOME", home)
        .env_remove("YTD_CONFIG")
        .env_remove("XDG_CONFIG_HOME");
    command
}

impl Fixture {
    fn run(&self) -> Command {
        let mut command = ytd(self.dir.path());
        command.arg("--config").arg(&self.config);
        command
    }

    fn add_config(&self, text: &str) {
        let mut config = std::fs::read_to_string(&self.config).unwrap();
        config.push_str(text);
        std::fs::write(&self.config, config).unwrap();
    }

    fn recorded_env(&self) -> String {
        std::fs::read_to_string(self.dir.path().join("yt-dlp.env")).unwrap()
    }

    fn recorded(&self) -> String {
        std::fs::read_to_string(self.dir.path().join("yt-dlp.args")).unwrap()
    }
}

#[test]
fn downloads_with_configured_settings() {
    let fixture = fixture();
    fixture
        .run()
        .args(["get", "https://example.com/a"])
        .assert()
        .success();
    assert_eq!(
        fixture.recorded(),
        "--paths\n/downloads\n--output\n%(id)s\n--no-playlist\n--merge-output-format\nmp4\n--remux-video\nmp4\n--cookies-from-browser\nchrome\n--\nhttps://example.com/a\n"
    );
}

#[test]
fn passes_options_through() {
    let fixture = fixture();
    fixture
        .run()
        .args([
            "get",
            "--audio",
            "--dir",
            "/music",
            "u1",
            "--",
            "--no-mtime",
        ])
        .assert()
        .success();
    assert_eq!(
        fixture.recorded(),
        "--paths\n/music\n--output\n%(id)s\n--no-playlist\n--extract-audio\n--audio-format\nmp3\n--cookies-from-browser\nchrome\n--no-mtime\n--\nu1\n"
    );
}

#[test]
fn no_cookies_leaves_out_the_browser_option() {
    let fixture = fixture();
    fixture
        .run()
        .args(["list", "--no-cookies", "u1"])
        .assert()
        .success();
    assert_eq!(
        fixture.recorded(),
        "--flat-playlist\n--dump-single-json\n--\nu1\n"
    );
}

#[test]
fn cookies_come_from_the_configured_browser() {
    let fixture = fixture();
    fixture.add_config("cookies_from_browser = \"chrome:Profile 1\"\n");
    fixture.run().args(["list", "u1"]).assert().success();
    fixture
        .run()
        .args(["list", "--no-cookies", "u2"])
        .assert()
        .success();
    assert_eq!(
        fixture.recorded(),
        "--flat-playlist\n--dump-single-json\n--cookies-from-browser\nchrome:Profile 1\n--\nu1\n\
         --flat-playlist\n--dump-single-json\n--\nu2\n"
    );
}

#[test]
fn reports_yt_dlp_failure() {
    let fixture = fixture();
    fixture
        .run()
        .args(["get", "u1"])
        .env("FAKE_EXIT", "3")
        .assert()
        .failure()
        .code(1)
        .stderr(predicate::str::contains("failed: exit status: 3"));
}

#[test]
fn reports_missing_binary() {
    let fixture = fixture();
    std::fs::write(&fixture.config, "yt_dlp_binary = \"/missing/yt-dlp\"\n").unwrap();
    fixture
        .run()
        .args(["get", "u1"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("run /missing/yt-dlp"));
}

#[test]
fn missing_config_aborts_with_help() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join(".config/tools/ytd.toml");
    ytd(dir.path())
        .args(["get", "u1"])
        .assert()
        .failure()
        .code(1)
        .stderr(predicate::str::contains(format!(
            "no configuration file at {}",
            config.display()
        )))
        .stderr(predicate::str::contains(format!(
            "ytd config init > \"{}\"",
            config.display()
        )))
        .stderr(predicate::str::contains("Usage: ytd"));
    assert!(!dir.path().join(".config").exists());
}

#[test]
fn honors_config_environment_variable() {
    let fixture = fixture();
    ytd(fixture.dir.path())
        .env("YTD_CONFIG", &fixture.config)
        .args(["get", "u1"])
        .assert()
        .success();
    assert!(fixture.recorded().ends_with("--\nu1\n"));
}

#[test]
fn requires_a_url() {
    fixture()
        .run()
        .arg("get")
        .assert()
        .failure()
        .stderr(predicate::str::contains("<URL>"));
}

#[test]
fn reports_version() {
    let dir = tempfile::tempdir().unwrap();
    ytd(dir.path())
        .arg("--version")
        .assert()
        .success()
        .stdout(predicate::str::is_match(r"^ytd \S+ ([0-9a-f]{7}|unknown)\n$").unwrap());
}

#[test]
fn lists_playlist_entries() {
    let fixture = fixture();
    fixture
        .run()
        .args(["list", "https://example.com/playlist"])
        .assert()
        .success();
    assert_eq!(
        fixture.recorded(),
        "--flat-playlist\n--dump-single-json\n--cookies-from-browser\nchrome\n--\nhttps://example.com/playlist\n"
    );
}

#[test]
fn accepts_config_after_command() {
    let fixture = fixture();
    ytd(fixture.dir.path())
        .args(["list", "u1", "--config"])
        .arg(&fixture.config)
        .assert()
        .success();
    assert!(fixture.recorded().ends_with("--\nu1\n"));
}

#[test]
fn requires_a_command() {
    fixture()
        .run()
        .arg("u1")
        .assert()
        .failure()
        .stderr(predicate::str::contains("unrecognized subcommand"));
}

#[test]
fn passes_env_defaults_to_yt_dlp() {
    let fixture = fixture();
    fixture.add_config("[env]\nYTD_TEST_DEFAULT = \"from file\"\n");
    fixture.run().args(["get", "u1"]).assert().success();
    assert!(
        fixture
            .recorded_env()
            .contains("YTD_TEST_DEFAULT=from file\n")
    );
}

#[test]
fn environment_overrides_env_defaults() {
    let fixture = fixture();
    fixture.add_config("[env]\nYTD_TEST_DEFAULT = \"from file\"\n");
    fixture
        .run()
        .env("YTD_TEST_DEFAULT", "from environment")
        .args(["get", "u1"])
        .assert()
        .success();
    assert!(
        fixture
            .recorded_env()
            .contains("YTD_TEST_DEFAULT=from environment\n")
    );
}

#[test]
fn honors_xdg_config_home() {
    let fixture = fixture();
    let xdg = fixture.dir.path().join("xdg");
    std::fs::create_dir_all(xdg.join("tools")).unwrap();
    std::fs::rename(&fixture.config, xdg.join("tools/ytd.toml")).unwrap();
    ytd(fixture.dir.path())
        .env("XDG_CONFIG_HOME", &xdg)
        .args(["get", "u1"])
        .assert()
        .success();
    assert!(fixture.recorded().ends_with("--\nu1\n"));
}

#[test]
fn reports_invalid_config() {
    let fixture = fixture();
    fixture.add_config(
        "[env
",
    );
    fixture
        .run()
        .args(["get", "u1"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("parse config"));
}

#[test]
fn expands_configured_alias() {
    let fixture = fixture();
    fixture.add_config("[aliases]\nm = \"get --audio --dir /music\"\n");
    fixture.run().args(["m", "u1"]).assert().success();
    assert_eq!(
        fixture.recorded(),
        "--paths\n/music\n--output\n%(id)s\n--no-playlist\n--extract-audio\n--audio-format\nmp3\n--cookies-from-browser\nchrome\n--\nu1\n"
    );
}

#[test]
fn alias_can_pass_yt_dlp_options() {
    let fixture = fixture();
    fixture.add_config("[aliases]\nhd = \"get -- --format best\"\n");
    fixture.run().args(["hd", "u1"]).assert().success();
    assert!(fixture.recorded().ends_with("--format\nbest\n--\nu1\n"));
}

#[test]
fn reads_aliases_from_config_equals_option() {
    let fixture = fixture();
    fixture.add_config("[aliases]\ns = \"list\"\n");
    ytd(fixture.dir.path())
        .arg(format!("--config={}", fixture.config.display()))
        .args(["s", "u1"])
        .assert()
        .success();
    assert!(fixture.recorded().starts_with("--flat-playlist\n"));
}

#[test]
fn config_init_prints_default_config_without_creating_it() {
    let dir = tempfile::tempdir().unwrap();
    ytd(dir.path())
        .args(["config", "init"])
        .assert()
        .success()
        .stdout(predicate::str::starts_with("# ytd configuration."))
        .stdout(predicate::str::contains("# yt_dlp_binary = \"yt-dlp\"\n"));
    assert!(!dir.path().join(".config").exists());
}

#[test]
fn config_init_output_is_a_usable_config() {
    let dir = tempfile::tempdir().unwrap();
    let output = ytd(dir.path()).args(["config", "init"]).output().unwrap();
    let config = dir.path().join(".config/tools/ytd.toml");
    std::fs::create_dir_all(config.parent().unwrap()).unwrap();
    std::fs::write(config, output.stdout).unwrap();
    ytd(dir.path())
        .env("PATH", "")
        .args(["get", "u1"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("run yt-dlp"));
}

#[test]
fn config_init_help_and_version_ignore_broken_config() {
    let fixture = fixture();
    fixture.add_config("[env\n");
    for args in [&["config", "init"][..], &["--help"], &["--version"]] {
        fixture.run().args(args).assert().success();
    }
    fixture.run().args(["get", "u1"]).assert().failure();
}

#[test]
fn help_works_without_config() {
    let dir = tempfile::tempdir().unwrap();
    ytd(dir.path())
        .arg("--help")
        .assert()
        .success()
        .stdout(predicate::str::contains("config"));
}

#[test]
fn examples_work_without_config() {
    let dir = tempfile::tempdir().unwrap();
    ytd(dir.path())
        .arg("examples")
        .assert()
        .success()
        .stdout(predicate::str::contains("ytd get --type all "))
        .stdout(predicate::str::contains("ytd get --audio "));
    assert!(!dir.path().join(".config").exists());
}

#[test]
fn config_init_can_be_reached_through_an_alias() {
    let fixture = fixture();
    fixture.add_config("[aliases]\ni = \"config init\"\n");
    fixture
        .run()
        .arg("i")
        .assert()
        .success()
        .stdout(predicate::str::starts_with("# ytd configuration."));
}

#[test]
fn accepts_video_id_starting_with_a_dash() {
    let fixture = fixture();
    fixture
        .run()
        .args(["get", "-jAq6qRM4nk"])
        .assert()
        .success();
    assert!(
        fixture
            .recorded()
            .ends_with("--\nhttps://www.youtube.com/watch?v=-jAq6qRM4nk\n")
    );
}

#[test]
fn accepts_dashed_video_id_after_an_alias() {
    let fixture = fixture();
    fixture.add_config("[aliases]\nhd = \"get -- --format best\"\n");
    fixture.run().args(["hd", "-jAq6qRM4nk"]).assert().success();
    assert!(
        fixture
            .recorded()
            .ends_with("--format\nbest\n--\nhttps://www.youtube.com/watch?v=-jAq6qRM4nk\n")
    );
}

#[test]
fn mistyped_option_is_still_an_error() {
    fixture()
        .run()
        .args(["get", "--audoi", "u1"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("unexpected argument"));
}

#[test]
fn list_extracts_playlist_from_video_url() {
    let fixture = fixture();
    fixture
        .run()
        .args([
            "list",
            "https://www.youtube.com/watch?v=ajHK8gJcS_U&list=PLBM6cXvJ9jZShrKjJPWs8DxzND8c12u-t&pp=0gcJCR0Ga94AFGB0",
        ])
        .assert()
        .success();
    assert!(fixture.recorded().ends_with(
        "--\nhttps://www.youtube.com/playlist?list=PLBM6cXvJ9jZShrKjJPWs8DxzND8c12u-t\n"
    ));
}

const SRT: &str = "1\n00:00:01,000 --> 00:00:02,000\nHello there\n\n2\n00:00:02,000 --> 00:00:03,000\nHello there\nand welcome\n";

#[test]
fn transcript_saves_plain_text_and_prints_its_path() {
    let fixture = fixture();
    let dir = fixture.dir.path().join("out");
    let text = dir.join("Title [id].en.txt");
    fixture
        .run()
        .env("FAKE_SRT", SRT)
        .args(["get", "--transcript", "--dir"])
        .arg(&dir)
        .arg("https://example.com/a")
        .assert()
        .success()
        .stdout(format!("{}\n", text.display()));
    assert_eq!(
        std::fs::read_to_string(text).unwrap(),
        "Hello there and welcome\n"
    );
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
    assert!(fixture.recorded().contains("--skip-download\n"));
}

#[test]
fn transcript_reports_when_there_are_no_captions() {
    let fixture = fixture();
    let dir = fixture.dir.path().join("out");
    fixture
        .run()
        .args(["get", "--transcript", "--dir"])
        .arg(&dir)
        .arg("u1")
        .assert()
        .failure()
        .stderr(predicate::str::contains("no transcript available"));
    assert!(!dir.exists());
}

#[test]
fn transcript_reports_yt_dlp_failure() {
    let fixture = fixture();
    fixture
        .run()
        .env("FAKE_EXIT", "3")
        .args(["get", "--transcript", "u1"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("failed: exit status: 3"));
}

#[test]
fn transcript_can_be_reached_through_an_alias() {
    let fixture = fixture();
    fixture.add_config("[aliases]\ntranscript = \"get --transcript\"\n");
    let dir = fixture.dir.path().join("out");
    fixture
        .run()
        .env("FAKE_SRT", SRT)
        .args(["transcript", "--lang", "en", "--dir"])
        .arg(&dir)
        .arg("u1")
        .assert()
        .success();
    assert!(dir.join("Title [id].en.txt").exists());
}

#[test]
fn type_all_extracts_the_audio_from_the_video() {
    let fixture = fixture();
    let dir = fixture.dir.path().join("out");
    let video = dir.join("Title [id].mp4");
    let audio = dir.join("Title [id].mp3");
    let text = dir.join("Title [id].en.txt");
    fixture
        .run()
        .env("FAKE_SRT", SRT)
        .args(["get", "--type=all", "--dir"])
        .arg(&dir)
        .arg("u1")
        .assert()
        .success()
        .stdout(format!("{}\n{}\n", audio.display(), text.display()));
    assert!(video.exists() && audio.exists() && text.exists());
    let recorded = fixture.recorded();
    let runs: Vec<_> = recorded.split_inclusive("--\nu1\n").collect();
    assert_eq!(runs.len(), 2);
    assert!(runs[0].contains("--remux-video\nmp4\n--print-to-file\nafter_move:filepath\n"));
    assert!(!recorded.contains("--extract-audio"));
    assert!(runs[1].contains("--skip-download\n"));
    assert_eq!(
        std::fs::read_to_string(fixture.dir.path().join("ffmpeg.args")).unwrap(),
        format!(
            "-nostdin\n-loglevel\nerror\n-y\n-i\n{}\n-vn\n-codec:a\nlibmp3lame\n-q:a\n5\n{}\n",
            video.display(),
            audio.display()
        )
    );
}

#[test]
fn audio_alone_is_still_downloaded_by_yt_dlp() {
    let fixture = fixture();
    fixture
        .run()
        .args(["get", "--type", "mp3", "u1"])
        .assert()
        .success();
    assert!(fixture.recorded().contains("--extract-audio\n"));
    assert!(!fixture.dir.path().join("ffmpeg.args").exists());
}

#[test]
fn reports_ffmpeg_failure() {
    let fixture = fixture();
    fixture
        .run()
        .env("FAKE_FFMPEG_EXIT", "4")
        .args(["get", "--type", "mp4,mp3", "--dir"])
        .arg(fixture.dir.path().join("out"))
        .arg("u1")
        .assert()
        .failure()
        .stderr(predicate::str::contains("ffmpeg failed: exit status: 4"));
}

#[test]
fn type_stops_at_the_first_failed_run() {
    let fixture = fixture();
    fixture
        .run()
        .env("FAKE_EXIT", "3")
        .args(["get", "--type", "mp4,txt", "u1"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("failed: exit status: 3"));
    assert_eq!(fixture.recorded().matches("--\nu1\n").count(), 1);
}

#[test]
fn lang_needs_a_transcript() {
    fixture()
        .run()
        .args(["get", "--lang", "fr", "u1"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("--lang needs --type txt"));
}

// A fake editor that records its arguments and appends a line to the file.
const EDITOR: &str = r#"#!/bin/sh
printf '%s\n' "$@" > "$0.args"
for arg; do last=$arg; done
printf '# edited\n' >> "$last"
exit "${FAKE_EDITOR_EXIT:-0}"
"#;

impl Fixture {
    fn editor(&self, name: &str) -> PathBuf {
        let path = self.dir.path().join(name);
        std::fs::write(&path, EDITOR).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    fn edit(&self) -> Command {
        let mut command = self.run();
        command
            .args(["config", "edit"])
            .env_remove("VISUAL")
            .env_remove("EDITOR")
            .env("PATH", self.dir.path());
        command
    }
}

#[test]
fn config_prints_location_and_contents_by_default() {
    let fixture = fixture();
    let contents = std::fs::read_to_string(&fixture.config).unwrap();
    let expected = format!("# {}\n\n{contents}", fixture.config.display());
    for args in [&["config"][..], &["config", "print"]] {
        fixture
            .run()
            .args(args)
            .assert()
            .success()
            .stdout(expected.clone());
    }
}

#[test]
fn config_print_finds_the_default_location() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join(".config/ytd.toml");
    std::fs::create_dir_all(config.parent().unwrap()).unwrap();
    std::fs::write(&config, "extra_args = []\n").unwrap();
    ytd(dir.path())
        .arg("config")
        .assert()
        .success()
        .stdout(format!("# {}\n\nextra_args = []\n", config.display()));
}

#[test]
fn config_works_with_a_broken_config() {
    let fixture = fixture();
    fixture.add_config("[env\n");
    fixture
        .run()
        .arg("config")
        .assert()
        .success()
        .stdout(predicate::str::ends_with("[env\n"));
    fixture.editor("vi");
    fixture.edit().assert().success();
    assert!(fixture.dir.path().join("vi.args").exists());
}

#[test]
fn config_reports_a_missing_config() {
    let dir = tempfile::tempdir().unwrap();
    for args in [&["config"][..], &["config", "edit"]] {
        // No real editor can run, even if the check for the file fails.
        ytd(dir.path())
            .env_remove("VISUAL")
            .env_remove("EDITOR")
            .env("PATH", dir.path())
            .args(args)
            .assert()
            .failure()
            .stderr(predicate::str::contains("no configuration file at"));
    }
}

#[test]
fn config_edit_uses_visual_first() {
    let fixture = fixture();
    fixture.editor("visual");
    fixture.editor("editor");
    // By name on the fixture's PATH, so that a temporary directory with a space
    // in its path can't split the program.
    fixture
        .edit()
        .env("VISUAL", "visual -w")
        .env("EDITOR", "editor")
        .assert()
        .success();
    let recorded = std::fs::read_to_string(fixture.dir.path().join("visual.args")).unwrap();
    assert_eq!(recorded, format!("-w\n{}\n", fixture.config.display()));
    assert!(!fixture.dir.path().join("editor.args").exists());
    let contents = std::fs::read_to_string(&fixture.config).unwrap();
    assert!(contents.ends_with("# edited\n"));
}

#[test]
fn config_edit_falls_back_to_editor_then_vim_then_vi() {
    let fixture = fixture();
    // The editors that ran, each removing its record so that the next run starts
    // without one.
    let ran = || {
        ["editor", "vim", "vi"]
            .into_iter()
            .filter(|name| {
                std::fs::remove_file(fixture.dir.path().join(format!("{name}.args"))).is_ok()
            })
            .collect::<Vec<_>>()
    };
    fixture.editor("vi");
    fixture.edit().assert().success();
    assert_eq!(ran(), ["vi"]);
    fixture.editor("vim");
    fixture.edit().assert().success();
    assert_eq!(ran(), ["vim"]);
    fixture.editor("editor");
    fixture.edit().env("EDITOR", "editor").assert().success();
    assert_eq!(ran(), ["editor"]);
}

#[test]
fn config_edit_without_an_editor_is_an_error() {
    let fixture = fixture();
    let before = std::fs::read_to_string(&fixture.config).unwrap();
    fixture
        .edit()
        .assert()
        .failure()
        .stderr(predicate::str::contains("no editor found"));
    assert_eq!(std::fs::read_to_string(&fixture.config).unwrap(), before);
}

#[test]
fn alias_may_replace_a_config_command() {
    let fixture = fixture();
    fixture.add_config("[aliases]\n\"config print\" = \"examples\"\n");
    fixture
        .run()
        .args(["config", "print"])
        .assert()
        .success()
        .stdout(predicate::str::starts_with("Examples of saving files"));
}

#[test]
fn config_uses_the_file_the_aliases_came_from() {
    let fixture = fixture();
    let other = fixture.dir.path().join("other.toml");
    std::fs::write(&other, "extra_args = []\n").unwrap();
    fixture.add_config(&format!(
        "[aliases]\ncfg = \"config print --config {}\"\n",
        other.display()
    ));
    fixture
        .run()
        .arg("cfg")
        .assert()
        .success()
        .stdout(predicate::str::starts_with(format!(
            "# {}\n",
            fixture.config.display()
        )));
}

#[test]
fn mistyped_config_command_without_a_config_is_a_usage_error() {
    let dir = tempfile::tempdir().unwrap();
    for args in [&["config", "show"][..], &["examples", "extra"]] {
        ytd(dir.path())
            .args(args)
            .assert()
            .code(2)
            .stderr(predicate::str::contains("no configuration file").not());
    }
    ytd(dir.path())
        .args(["get", "u1"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("no configuration file"));
}

#[test]
fn config_edit_does_not_replace_a_missing_visual() {
    let fixture = fixture();
    fixture.editor("vi");
    fixture
        .edit()
        .env("VISUAL", "no-such-editor -w")
        .assert()
        .failure()
        .stderr(predicate::str::contains(
            "editor not found: VISUAL is \"no-such-editor -w\"",
        ));
    assert!(!fixture.dir.path().join("vi.args").exists());
}

#[test]
fn config_edit_reports_editor_failure() {
    let fixture = fixture();
    fixture.editor("vi");
    fixture
        .edit()
        .env("FAKE_EDITOR_EXIT", "3")
        .assert()
        .failure()
        .stderr(predicate::str::contains("vi failed"));
}
