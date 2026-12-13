"""Controls for the source-only CLI inventory checker."""
import unittest

from check_reference_cli import exit_rows, option_rows


def table(*rows):
    return "const OPTIONS = [\n" + "\n".join(rows) + "\n];\n"


class ReferenceCliTests(unittest.TestCase):
    def test_option_metadata(self):
        rows = option_rows(table(
            "    { name: 'help', short: 'h', bool: true },",
            "    { name: 'input', arg: 'FILE', multiple: true },",
            "    { name: 'hidden', arg: 'VALUE', modes: ['site-to-site'] },",
        ))
        self.assertEqual(rows, [
            ["help", "boolean", "h", "no", "offered", "reference-only"],
            ["input", "value", "-", "yes", "offered", "reference-only"],
            ["hidden", "value", "-", "no", "hidden", "reference-only"],
        ])

    def test_duplicate_option_rejected(self):
        row = "    { name: 'help', bool: true },"
        with self.assertRaises(ValueError):
            option_rows(table(row, row))

    def test_ambiguous_kind_rejected(self):
        with self.assertRaises(ValueError):
            option_rows(table("    { name: 'bad', arg: 'FILE', bool: true },"))

    def test_startup_exit_inventory(self):
        source = "static void fatal(const char *msg) {\n    _exit(1);\n}\n"
        source += "int main(void) {\n    fatal(\"failure\");\n}\n"
        self.assertEqual(exit_rows(source), [["2", "direct-exit", "1"],
                                             ["5", "fatal-helper", "1"]])
        with self.assertRaises(ValueError):
            exit_rows(source + "_exit(2);\n")


if __name__ == "__main__":
    unittest.main()
