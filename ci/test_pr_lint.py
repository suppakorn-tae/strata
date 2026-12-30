"""Regression checks for PR metadata rules."""

import unittest
from pathlib import Path

from pr_lint import errors

TITLE = "refactor(web-23): share controls"
BODY = "## Summary\r\nUse shared controls.\r\n## Verification\r\n- Tests passed."


class MetadataTests(unittest.TestCase):
    def test_small_change(self):
        self.assertEqual(list(errors(TITLE, BODY)), [])

    def test_invalid_titles(self):
        for title in ("update", "fix: missing scope", "foo(web): change", "fix(web): "):
            with self.subTest(title=title):
                self.assertEqual(len(list(errors(title, BODY))), 1)

    def test_breaking(self):
        title = "feat(api)!: remove legacy endpoint"
        self.assertTrue(list(errors(title, BODY)))
        self.assertFalse(list(errors(title, BODY + "\n\nBREAKING CHANGE: Use v2.")))

    def test_template(self):
        template = Path(__file__).resolve().parents[1] / ".github/pull_request_template.md"
        for body in ("", template.read_text(), "<!--\n" + BODY + "\n-->"):
            self.assertGreaterEqual(len(list(errors(TITLE, body))), 2)

    def test_section_boundaries(self):
        self.assertTrue(list(errors(TITLE, "## Summary\n## Verification\nPassed")))
        self.assertTrue(list(errors(TITLE, BODY + "\n## Changes\n<!-- prompt -->")))
