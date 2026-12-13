"""Compiler-backed controls for primary-file definition census."""
from pathlib import Path
import tempfile
import unittest

from reference_functions import local_definitions, scan_file


class ReferenceFunctionsTests(unittest.TestCase):
    def test_primary_definitions_and_header_definitions_are_separate(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "main.c").write_text(
                '#include <stdlib.h>\n#include "proxy.h"\n'
                'static int prototype(int a);\n'
                'static int prototype(int a) { return a; }\n'
                'int external(int a) { return a + helper(a); }\n'
                '#if 0\nint inactive(void) { return 0; }\n#endif\n'
                'int main(void) { return external(2); }\n', encoding="utf-8"
            )
            (root / "proxy.h").write_text(
                'static inline int helper(int a) { return a + 1; }\n'
                'int external(int a);\n', encoding="utf-8"
            )
            rows = scan_file(root, "main.c", "clang")
            self.assertEqual([(r[1], r[2], r[3]) for r in rows],
                             [("prototype", "4", "internal"), ("external", "5", "external"),
                              ("main", "9", "external")])
            rows = scan_file(root, "proxy.h", "clang")
            self.assertEqual([(r[1], r[2], r[3], r[4]) for r in rows],
                             [("helper", "1", "internal", "yes")])

    def test_invalid_source_offset_fails_closed(self):
        ast = {"kind": "TranslationUnitDecl", "inner": [
            {"kind": "FunctionDecl", "name": "missing", "loc": {"offset": 1},
             "inner": [{"kind": "CompoundStmt"}]}
        ]}
        with self.assertRaises(ValueError):
            local_definitions(ast, Path("main.c"), "main.c", b"int a(void) {}")

    def test_duplicate_definition_is_rejected(self):
        node = {"kind": "FunctionDecl", "name": "a", "loc": {"offset": 4},
                "inner": [{"kind": "CompoundStmt"}]}
        ast = {"kind": "TranslationUnitDecl", "inner": [node, node]}
        with self.assertRaises(ValueError):
            local_definitions(ast, Path("main.c"), "main.c", b"int a(void) {}")

    def test_invalid_ast_root_rejected(self):
        with self.assertRaises(ValueError):
            local_definitions({"kind": "FunctionDecl"}, Path("main.c"), "main.c", b"")


if __name__ == "__main__":
    unittest.main()
