"""Negative controls for reference test registration and mapping checks."""
from pathlib import Path
import tempfile
import unittest

from reference_test_manifest import named_tests, read_tsv, verify_coverage


class ReferenceManifestTests(unittest.TestCase):
    def test_registration_order(self):
        source = """
static void test_a(void) {}
static void test_b(void) {}
RUN_TEST(b);
RUN_TEST(a);
"""
        self.assertEqual(named_tests(source, "sample"), ["test_b", "test_a"])

    def test_unregistered_test_rejected(self):
        with self.assertRaises(ValueError):
            named_tests("static void test_a(void) {} static void test_b(void) {} RUN_TEST(a);", "sample")

    def test_duplicate_registration_rejected(self):
        with self.assertRaises(ValueError):
            named_tests("static void test_a(void) {} RUN_TEST(a); RUN_TEST(a);", "sample")

    def test_invalid_selector_rejected(self):
        with self.assertRaises(ValueError):
            verify_coverage([["test_a", "mapped", "../outside.rs::test_a", "test"]], ["test_a"])

    def test_deferred_with_target_rejected(self):
        with self.assertRaises(ValueError):
            verify_coverage([["test_a", "deferred", "tests/a.rs::test_a", "test"]], ["test_a"])

    def test_missing_mapping_rejected(self):
        with self.assertRaises(ValueError):
            verify_coverage([], ["test_a"])

    def test_positive_mapping_and_missing_function(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            (root / "tests").mkdir()
            (root / "tests/example.rs").write_text("#[test]\nfn example() {}\n", encoding="utf-8")
            rows = [["test_a", "partial", "tests/example.rs::example", "limited scope"]]
            self.assertEqual(verify_coverage(rows, ["test_a"], root)["partial"], 1)
            rows[0][2] = "tests/example.rs::missing"
            with self.assertRaises(ValueError):
                verify_coverage(rows, ["test_a"], root)

    def test_malformed_tsv_rejected(self):
        with tempfile.TemporaryDirectory() as temporary:
            path = Path(temporary) / "manifest.tsv"
            path.write_text("a\tb\nvalue\n", encoding="utf-8")
            with self.assertRaises(ValueError):
                read_tsv(path, ["a", "b"])


if __name__ == "__main__":
    unittest.main()
