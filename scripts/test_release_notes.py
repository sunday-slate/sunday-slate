"""Tests for scripts/release_notes.py. Run with `just test-scripts`."""

import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

SCRIPT = Path(__file__).resolve().parent / "release_notes.py"

CHANGELOG = """# Changelog

## 0.3.0 - 2027-01-08

New notes.

### Players

- More.

## 0.2.0 - 2026-12-18

Old notes.
"""


class ReleaseNotesTest(unittest.TestCase):
    def run_script(self, tag, version="0.3.0", changelog=CHANGELOG):
        with tempfile.TemporaryDirectory() as root:
            root = Path(root)
            (root / "scripts").mkdir()
            shutil.copy(SCRIPT, root / "scripts")
            (root / "Cargo.toml").write_text(f'[workspace.package]\nversion = "{version}"\n')
            (root / "CHANGELOG.md").write_text(changelog)
            return subprocess.run(
                [sys.executable, root / "scripts" / SCRIPT.name, tag],
                capture_output=True,
                text=True,
            )

    def test_prints_only_the_matching_section(self):
        result = self.run_script("v0.3.0")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout, "New notes.\n\n### Players\n\n- More.\n")

    def test_rejects_a_tag_that_does_not_match_the_version(self):
        for tag in ["v0.2.0", "0.3.0", "v0.3.0-rc1"]:
            with self.subTest(tag=tag):
                result = self.run_script(tag)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("expected 'v0.3.0'", result.stderr)

    def test_rejects_a_missing_or_empty_section(self):
        for changelog in [
            "# Changelog\n\n## 0.2.0\n\nOld notes.\n",
            "# Changelog\n\n## 0.3.0 - 2027-01-08\n\n## 0.2.0\n\nOld notes.\n",
            "# Changelog\n\n## 0.3.01\n\nOther notes.\n",
        ]:
            with self.subTest(changelog=changelog):
                result = self.run_script("v0.3.0", changelog=changelog)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("no '## 0.3.0' section", result.stderr)


if __name__ == "__main__":
    unittest.main()
