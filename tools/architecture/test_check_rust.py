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


    def test_function_exact_boundaries(self):
        for count in (60, 61, 100, 101):
            source = "fn sample() {\n" + "\n" * (count - 2) + "}\n"
            report = self.evaluate({"src/lib.rs": source})
            key = "function-lines:src/lib.rs:sample#1"
            self.assertEqual(key in report["warnings"], count > 60)
            self.assertEqual(key in report["violations"], count > 100)
            if count > 60:
                self.assertEqual(report["warnings"][key], count)

    def test_complexity_exact_boundaries(self):
        for count in (10, 11, 20, 21):
            source = "fn sample() {\n" + "if true {}\n" * (count - 1) + "}\n"
            report = self.evaluate({"src/lib.rs": source})
            key = "complexity:src/lib.rs:sample#1"
            self.assertEqual(key in report["warnings"], count > 10)
            self.assertEqual(key in report["violations"], count > 20)
            if count > 10:
                self.assertEqual(report["warnings"][key], count)

    def test_dependency_exact_boundaries(self):
        for count in (15, 16, 20, 21):
            deps = "\n[dependencies]\n" + "".join(f'd{i} = "1"\n' for i in range(count))
            report = self.evaluate({"src/lib.rs": ""}, deps)
            key = "external-dependencies:awg-proxy-rust"
            self.assertEqual(key in report["warnings"], count > 15)
            self.assertEqual(key in report["violations"], count > 20)

    def test_fanout_exact_boundaries(self):
        names = ["config", "protocol", "crypto", "buffer", "session",
                 "transport", "dns", "failover", "metrics"]
        for count in (5, 6, 8, 9):
            chosen = names[:count]
            files = {f"src/{name}.rs": "pub struct Thing;" for name in chosen}
            files["src/lib.rs"] = "\n".join(
                f"mod {name}; use crate::{name}::Thing as T{i};"
                for i, name in enumerate(chosen)
            )
            report = self.evaluate(files)
            key = "fanout:src/lib.rs"
            self.assertEqual(key in report["warnings"], count > 5)
            self.assertEqual(key in report["violations"], count > 8)

    def test_explicit_target_outside_inventory_rejected(self):
        for kind in ("test", "bench", "example"):
            manifest = f'\n[[{kind}]]\nname = "custom"\npath = "outside/check.rs"\n'
            with self.subTest(kind=kind), self.assertRaisesRegex(RuntimeError, "Explicit test/bench/example"):
                self.evaluate({"src/lib.rs": ""}, manifest)

    def test_nonstandard_build_script_rejected(self):
        with self.assertRaisesRegex(RuntimeError, "Nonstandard build script"):
            self.evaluate({"src/lib.rs": ""}, 'build = "outside/build.rs"\n')
        report = self.evaluate({"src/lib.rs": "", "build.rs": "fn main() {}"},
                               'build = "build.rs"\n')
        self.assertIn("build.rs", report["files"])

    def test_symlink_directory_and_broken_symlink_rejected(self):
        from check_rust import crate_inventory, inventory

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "Cargo.toml").write_text(
                '[package]\nname = "awg-proxy-rust"\nversion = "0.1.0"\n', encoding="utf-8"
            )
            (root / "src").mkdir()
            (root / "src/lib.rs").write_text("", encoding="utf-8")
            (root / "outside").mkdir()
            (root / "src/hidden").symlink_to(root / "outside", target_is_directory=True)
            policy = tomllib.loads(POLICY.read_text(encoding="utf-8"))
            crates = crate_inventory(root, policy)
            with self.assertRaisesRegex(RuntimeError, "symlinked source inventory entry"):
                inventory(root, crates)
            (root / "src/hidden").unlink()
            (root / "build.rs").symlink_to(root / "missing.rs")
            with self.assertRaisesRegex(RuntimeError, "symlinked build script"):
                inventory(root, crates)


    def test_custom_source_paths_block_production_inventory(self):
        for source in (
            '#[path = "../extra.rs"] mod config;',
            '#[cfg_attr(unix, path = "../extra.rs")] mod config;',
            '#[cfg(test)] mod t { #[path = "hidden.rs"] mod sample; }',
            '#[cfg_attr(unix, cfg_attr(test, path = "nested.rs"))] mod config;',
        ):
            with self.subTest(source=source):
                report = self.evaluate({"src/lib.rs": source})
                self.assertTrue(any(
                    key.startswith("source-boundary:src/lib.rs:")
                    and key.endswith(":custom-module-path")
                    for key in report["violations"]
                ))

    def test_direct_source_include_is_blocked_but_data_includes_are_not(self):
        report = self.evaluate({
            "src/lib.rs": 'include!("source.rs");\nconst DATA: &str = include_str!("x");',
        })
        keys = [key for key in report["violations"] if key.startswith("source-boundary:")]
        self.assertEqual(keys, ["source-boundary:src/lib.rs:1:source-include"])
        report = self.evaluate({
            "src/lib.rs": 'const DATA: &[u8] = include_bytes!("fixture.bin");',
            "tests/example.rs": '#[path = "example/helper.rs"] mod helper;',
            "tests/example/helper.rs": "pub fn example() {}",
        })
        self.assertEqual(report["violations"], {})


if __name__ == "__main__":
    unittest.main()
