"""Runs scon against a temporary home directory, never the real ~/.ssh/config."""

import os
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

SCON = Path(__file__).resolve().parent.parent / "scon"
CONFIG = """\
Host web1
  HostName web1.example.com
Host db1 db2
# Host commented
Host *
  User me
"""
RULE = "  - -------------------------------------\n"
# Records its arguments, then exits with FAKE_EXIT.
EDITOR = """#!/bin/sh
printf '%s\\n' "$@" > "$HOME/editor.args"
exit "${FAKE_EXIT:-0}"
"""


class SconTest(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.home = Path(directory.name)
        self.config = self.home / ".ssh" / "config"
        self.config.parent.mkdir()
        self.config.write_text(CONFIG)

    def scon(self, *args, **env):
        return subprocess.run(
            [sys.executable, str(SCON), *args],
            env={"HOME": str(self.home), "PATH": os.defpath, **env},
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            check=False,
        )

    def check(self, result, status, stdout):
        self.assertEqual(
            (result.returncode, result.stdout, result.stderr), (status, stdout, "")
        )

    def add_editor(self, name):
        path = self.home / name
        path.write_text(EDITOR)
        path.chmod(0o755)

    def editor_args(self):
        return (self.home / "editor.args").read_text().splitlines()

    def test_lists_every_host_sorted(self):
        self.check(
            self.scon(),
            0,
            f'\nHostnames in "{self.config}" ....\n{RULE}'
            f"  * *\n  * db1 db2\n  * web1\n{RULE}",
        )

    def test_lists_matching_hosts(self):
        self.check(self.scon("web"), 0, "  * web1\n")
        self.check(self.scon("^db|^web"), 0, "  * db1 db2\n  * web1\n")

    def test_no_match_exits_1(self):
        self.check(self.scon("nope"), 1, "")

    def test_reports_an_invalid_regex(self):
        result = self.scon("*")
        self.assertEqual(result.returncode, 2)
        self.assertIn("scon: invalid regex: ", result.stderr)

    def test_reports_a_missing_config(self):
        self.config.unlink()
        result = self.scon()
        self.assertEqual((result.returncode, result.stdout), (2, ""))
        self.assertIn(str(self.config), result.stderr)

    def test_keeps_names_that_are_not_utf8(self):
        self.config.write_bytes(b"Host caf\xe9\n")
        result = subprocess.run(
            [sys.executable, str(SCON), "caf"],
            env={"HOME": str(self.home)},
            stdout=subprocess.PIPE,
            check=False,
        )
        self.assertEqual(result.stdout, b"  * caf\xe9\n")

    def test_help_in_any_case(self):
        expected = self.scon("--help").stdout
        self.assertTrue(expected.startswith("\nUsage: scon "))
        for option in ("--help", "-h", "--HELP", "-H"):
            self.check(self.scon(option), 0, expected)

    def test_rejects_unknown_options_and_extra_arguments(self):
        for args in (["--nope"], ["web", "db"], ["config", "nope"], ["-e", "web"]):
            result = self.scon(*args)
            self.assertEqual((result.returncode, result.stdout), (2, ""))
            self.assertIn("usage: scon", result.stderr.lower())

    def test_edit_uses_visual_with_options(self):
        self.add_editor("visual")
        for option in ("--edit", "-e", "-E"):
            self.check(self.scon(option, PATH=str(self.home), VISUAL="visual -w"), 0, "")
            self.assertEqual(self.editor_args(), ["-w", str(self.config)])
            (self.home / "editor.args").unlink()

    def test_edit_falls_back_to_editor_then_vim_then_vi(self):
        # Each editor added is chosen ahead of the ones before it.
        for name, env in (("vi", {}), ("vim", {}), ("mine", {"EDITOR": "mine -x"})):
            path = self.home / name
            path.write_text(f"#!/bin/sh\necho {name}\n")
            path.chmod(0o755)
            self.check(self.scon("-e", PATH=str(self.home), **env), 0, f"{name}\n")

    def test_edit_returns_the_editors_status(self):
        self.add_editor("vi")
        result = self.scon("--edit", PATH=str(self.home), FAKE_EXIT="3")
        self.assertEqual(result.returncode, 3)

    def test_edit_reports_a_missing_editor(self):
        result = self.scon("--edit", PATH=str(self.home), VISUAL="no-such-editor")
        self.assertEqual(result.returncode, 2)
        self.assertIn('editor not found: VISUAL is "no-such-editor"', result.stderr)
        result = self.scon("--edit", PATH=str(self.home))
        self.assertIn("no editor found", result.stderr)

    def add_settings(self, text, name=".config/tools/scon.toml"):
        path = self.home / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)
        return path

    def test_config_shows_the_defaults_without_a_file(self):
        path = self.home / ".config/tools/scon.toml"
        expected = (
            f"# Config file: {path} (missing, so these are the defaults)\n\n"
            'ssh_config = "~/.ssh/config"\n'
        )
        self.check(self.scon("config"), 0, expected)
        self.check(self.scon("config", "show"), 0, expected)
        self.assertFalse(path.exists())

    def test_settings_choose_the_ssh_config(self):
        (self.home / "other").write_text("Host other\n")
        path = self.add_settings('ssh_config = "~/other"\n')
        self.check(self.scon("."), 0, "  * other\n")
        self.check(
            self.scon("config"), 0, f'# Config file: {path}\n\nssh_config = "~/other"\n'
        )
        self.add_editor("vi")
        self.check(self.scon("--edit", PATH=str(self.home)), 0, "")
        self.assertEqual(self.editor_args(), [str(self.home / "other")])

    def test_config_lookup_order(self):
        xdg = {"XDG_CONFIG_HOME": str(self.home / "xdg")}
        # Each file added is chosen ahead of the ones before it.
        for name in (
            ".config/scon.toml",
            "xdg/scon.toml",
            ".config/tools/scon.toml",
            "xdg/tools/scon.toml",
        ):
            path = self.add_settings("", name)
            self.assertIn(f"file: {path}\n", self.scon("config", **xdg).stdout)
        named = str(self.add_settings("", "named.toml"))
        env = {**xdg, "SCON_CONFIG": named}
        self.assertIn(f"file: {named}\n", self.scon("config", **env).stdout)
        option = str(self.add_settings("", "option.toml"))
        for args in (["--config", option, "config"], ["config", f"--config={option}"]):
            self.assertIn(f"file: {option}\n", self.scon(*args, **env).stdout)

    def test_a_named_config_has_to_exist(self):
        for args, env in (
            (["--config", "/missing.toml"], {}),
            ([], {"SCON_CONFIG": "/missing.toml"}),
        ):
            result = self.scon(*args, **env)
            self.assertEqual((result.returncode, result.stdout), (2, ""))
            self.assertIn("/missing.toml", result.stderr)

    def test_rejects_invalid_settings(self):
        for text, message in (
            ("ssh_config = [\n", "parse config"),
            ('nope = "x"\n', "unknown setting nope"),
            ("ssh_config = 1\n", "needs text for ssh_config"),
            ('ssh_config = " "\n', "needs text for ssh_config"),
        ):
            self.add_settings(text)
            result = self.scon()
            self.assertEqual((result.returncode, result.stdout), (2, ""))
            self.assertIn(message, result.stderr)

    def test_config_init_prints_the_defaults_commented_out(self):
        self.add_settings("broken = [\n")
        result = self.scon("config", "init")
        self.check(result, 0, result.stdout)
        self.assertTrue(
            all(line.startswith("#") for line in result.stdout.splitlines() if line)
        )
        self.add_settings(result.stdout)
        defaults = self.scon("config").stdout.split("\n\n")[1]
        self.add_settings(result.stdout.replace("# ssh_config", "ssh_config"))
        self.assertEqual(self.scon("config").stdout.split("\n\n")[1], defaults)

    def test_config_edit_opens_the_file_even_when_broken(self):
        self.add_editor("vi")
        path = self.add_settings("broken = [\n")
        self.check(self.scon("config", "edit", PATH=str(self.home)), 0, "")
        self.assertEqual(self.editor_args(), [str(path)])

    def test_config_edit_explains_how_to_create_the_file(self):
        result = self.scon("config", "edit")
        self.assertEqual(result.returncode, 2)
        path = self.home / ".config/tools/scon.toml"
        self.assertIn(f'scon config init > "{path}"', result.stderr)

    def test_double_dash_searches_for_the_word_config(self):
        self.config.write_text("Host config1\nHost -dash\n")
        self.check(self.scon("--", "config"), 0, "  * config1\n")
        self.check(self.scon("--", "-dash"), 0, "  * -dash\n")

    def git(self, *args):
        identity = ["-c", "user.name=t", "-c", "user.email=t@example.com"]
        result = subprocess.run(
            ["git", "-C", str(self.home / "repo"), *identity, *args],
            env={**os.environ, "HOME": str(self.home), "GIT_CONFIG_NOSYSTEM": "1"},
            stdout=subprocess.PIPE,
            text=True,
            check=True,
        )
        return result.stdout.strip()

    def test_version_is_the_tag_and_commit(self):
        tool = self.home / "repo" / "scon"
        tool.mkdir(parents=True)
        for name in ("scon", "Makefile"):
            shutil.copy2(SCON.parent / name, tool)
        self.git("init", "-q")
        self.git("add", ".")
        self.git("commit", "-q", "-m", "one")
        sha = self.git("rev-parse", "--short=7", "HEAD")

        def installed():
            environment = {**os.environ, "HOME": str(self.home)}
            subprocess.run(
                ["make", "-s", "-C", str(tool), "install", f"PYTHON={sys.executable}"]
                + [f"BINDIR={self.home / 'bin'}"],
                env=environment,
                stdout=subprocess.DEVNULL,
                check=True,
            )
            return self.home / "bin" / "scon"

        def shown(script, option="--version"):
            return subprocess.check_output(
                [sys.executable, str(script), option], text=True
            )

        # Another tool's tag doesn't count.
        self.git("tag", "ytd-v9.9")
        for script in (tool / "scon", installed()):
            self.assertEqual(shown(script), f"scon dev {sha}\n")
        self.git("tag", "scon-v1.2")
        for script in (tool / "scon", installed()):
            self.assertEqual(shown(script), f"scon v1.2 {sha}\n")
            self.assertEqual(shown(script, "-V"), f"scon v1.2 {sha}\n")
        # A plain copy elsewhere doesn't report that place's commit.
        copy = self.home / "repo" / "copy"
        shutil.copy2(tool / "scon", copy)
        self.assertEqual(shown(copy), "scon dev unknown\n")


if __name__ == "__main__":
    unittest.main()
