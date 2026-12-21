"""Runs scon against a temporary home directory, never the real ~/.ssh/config."""

import os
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
        expected = "\nUsage: scon [regex]\n       scon [--edit|--help]\n"
        for option in ("--help", "-h", "--HELP", "-H"):
            self.check(self.scon(option), 0, expected)

    def test_rejects_unknown_options_and_extra_arguments(self):
        for args in (["--nope"], ["web", "db"]):
            result = self.scon(*args)
            self.assertEqual((result.returncode, result.stdout), (2, ""))
            self.assertTrue(result.stderr.startswith("Usage: scon"))

    def test_edit_uses_visual_with_options(self):
        self.add_editor("visual")
        for option in ("--edit", "-e", "-E"):
            self.check(self.scon(option, PATH=str(self.home), VISUAL="visual -w"), 0, "")
            self.assertEqual(self.editor_args(), ["-w", str(self.config)])
            (self.home / "editor.args").unlink()

    def test_edit_falls_back_to_vi(self):
        self.add_editor("vi")
        self.check(self.scon("--edit", PATH=str(self.home)), 0, "")
        self.assertEqual(self.editor_args(), [str(self.config)])

    def test_edit_returns_the_editors_status(self):
        self.add_editor("vi")
        result = self.scon("--edit", PATH=str(self.home), FAKE_EXIT="3")
        self.assertEqual(result.returncode, 3)

    def test_edit_reports_a_missing_editor(self):
        result = self.scon("--edit", PATH=str(self.home), VISUAL="no-such-editor")
        self.assertEqual(result.returncode, 2)
        self.assertIn("no-such-editor", result.stderr)


if __name__ == "__main__":
    unittest.main()
