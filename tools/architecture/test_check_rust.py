"""Positive and negative controls for the real AST-based gate."""
import os
from pathlib import Path
import tempfile
import tomllib
import unittest

from check_rust import measure, POLICY


class RulesTests(unittest.TestCase):
    def evaluate(self, files, manifest_extra=""):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "Cargo.toml").write_text(
                '[package]\nname = "awg-proxy-rust"\nversion = "0.1.0"\n'
                + manifest_extra, encoding="utf-8"
            )
            for name, source in files.items():
                target = root / name
                target.parent.mkdir(parents=True, exist_ok=True)
                target.write_text(source, encoding="utf-8")
            policy = tomllib.loads(POLICY.read_text(encoding="utf-8"))
            return measure(root, Path(os.environ["ARCH_SCANNER"]).resolve(), policy)

    def test_clean_and_test_only(self):
        report = self.evaluate({
            "src/lib.rs": "pub mod config;\n#[cfg(test)] mod tests { use super::*; }",
            "src/config.rs": "pub fn value() -> u8 { 1 }",
            "tests/fixture.rs": "use std::*;",
        })
        self.assertEqual(report["violations"], {})

    def test_file_boundaries(self):
        for count in (400, 401, 600, 601):
            report = self.evaluate({"src/lib.rs": "// filler\n" * count})
            key = "file-lines:src/lib.rs"
            self.assertEqual(key in report["warnings"], count > 400)
            self.assertEqual(key in report["violations"], count > 600)
        report = self.evaluate({"src/lib.rs": "", "tests/big.rs": "// fixture\n" * 1001})
        self.assertIn("file-lines:tests/big.rs", report["violations"])

    def test_function_and_complexity(self):
        source = "fn f() {\n" + "if true {}\n" * 21 + "\n" * 80 + "}\n"
        violations = self.evaluate({"src/lib.rs": source})["violations"]
        self.assertTrue(any(k.startswith("function-lines:") for k in violations))
        self.assertTrue(any(k.startswith("complexity:") for k in violations))

    def test_cycle_boundary_wildcard_unregistered(self):
        report = self.evaluate({
            "src/lib.rs": "mod config; mod protocol; mod mystery;",
            "src/config.rs": "use crate::protocol::*;",
            "src/protocol.rs": "use crate::config::Thing;",
            "src/mystery.rs": "pub struct Thing;",
        })
        for kind in ("cycle:", "module-boundary:", "wildcard:", "unregistered-module:"):
            self.assertTrue(any(k.startswith(kind) for k in report["violations"]), kind)

    def test_fanout(self):
        names = ["config", "protocol", "crypto", "buffer", "session",
                 "transport", "dns", "failover", "metrics"]
        files = {f"src/{name}.rs": "pub struct Thing;" for name in names}
        files["src/lib.rs"] = "\n".join(
            f"mod {name}; use crate::{name}::Thing as T{i};"
            for i, name in enumerate(names)
        )
        self.assertEqual(self.evaluate(files)["violations"]["fanout:src/lib.rs"], 9)

    def test_dependencies(self):
        deps = "\n[dependencies]\n" + "".join(
            f'd{i} = "1"\n' for i in range(21)
        )
        violations = self.evaluate({"src/lib.rs": ""}, deps)["violations"]
        self.assertEqual(violations["external-dependencies:awg-proxy-rust"], 21)

    def test_local_tool_dependency_is_rejected(self):
        report = self.evaluate({"src/lib.rs": ""},
                               '\n[dependencies]\naudit = { path = "tools/repository-audit" }\n')
        self.assertIn("unregistered-local-dependency:awg-proxy-rust->audit", report["violations"])


if __name__ == "__main__":
    unittest.main()
