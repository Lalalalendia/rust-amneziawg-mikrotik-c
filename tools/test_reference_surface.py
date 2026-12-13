"""Controls for the source surface classifier and harness admission."""
from pathlib import Path
import tempfile
import unittest

from check_reference_surface import category, verify_harnesses


class ReferenceSurfaceTests(unittest.TestCase):
    def test_category_boundaries(self):
        for path, expected in [
            ("src/test.h", "c-test"),
            ("src/main.c", "c-runtime"),
            ("tests/a.test.js", "external-test"),
            ("bench/a.c", "benchmark"),
            ("tools/a.js", "generator"),
            ("docs/a.html", "web"),
            ("docs/en/a.md", "documentation"),
            ("scripts/build.sh", "build-operation"),
            (".github/workflows/build.yml", "build-operation"),
            ("LICENSE", "repository"),
        ]:
            with self.subTest(path=path):
                self.assertEqual(category(path), expected)

    def test_positive_registry(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            (root / "tests").mkdir()
            (root / "tests/a.test.js").write_text(
                "const x = require('jsdom'); process.exit(0);", encoding="utf-8"
            )
            (root / "tests/b.test.sh").write_text("#!/bin/bash\n# docker\n", encoding="utf-8")
            rows = [
                ["tests/a.test.js", "UI", "M11", "offline-js", "Node.js, jsdom",
                 "fixture", "not-executed"],
                ["tests/b.test.sh", "integration", "M12", "isolated-docker", "Bash, Docker",
                 "fixture", "not-executed"],
            ]
            self.assertEqual(dict(verify_harnesses(rows, [row[0] for row in rows], root)),
                             {"offline-js": 1, "isolated-docker": 1})
            rows[1][4] = "Bash"
            with self.assertRaises(ValueError):
                verify_harnesses(rows, [row[0] for row in rows], root)

    def test_missing_harness_rejected(self):
        with self.assertRaises(ValueError):
            verify_harnesses([], ["tests/a.test.js"], Path("."))

    def test_unverified_pass_claim_rejected(self):
        rows = [["tests/a.test.js", "UI", "M11", "offline-js", "jsdom", "fixture", "passed"]]
        with self.assertRaises(ValueError):
            verify_harnesses(rows, ["tests/a.test.js"], Path("."))


if __name__ == "__main__":
    unittest.main()
