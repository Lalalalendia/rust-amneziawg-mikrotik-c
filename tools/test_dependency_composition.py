"""Offline controls for deterministic inventory and strict evidence reconciliation."""
import copy
import unittest

from dependency_composition import REGISTRY, inventory_scope, report_directory, serialize

MANIFEST = {"package": {"name": "sample", "version": "0.1.0"}}
LOCK = f'''
version = 4
[[package]]
name = "sample"
version = "0.1.0"
dependencies = ["dep"]
[[package]]
name = "dep"
version = "1.0.0"
source = "{REGISTRY}"
checksum = "{'a' * 64}"
[[package]]
name = "unused"
version = "2.0.0"
source = "{REGISTRY}"
checksum = "{'b' * 64}"
'''.encode()
METADATA = {
    "packages": [
        {"id": "root-absolute-path", "name": "sample", "version": "0.1.0", "source": None},
        {"id": "dep-cargo-id", "name": "dep", "version": "1.0.0", "source": REGISTRY},
    ],
    "workspace_members": ["root-absolute-path"],
    "resolve": {
        "root": "root-absolute-path",
        "nodes": [
            {"id": "root-absolute-path", "dependencies": ["dep-cargo-id"]},
            {"id": "dep-cargo-id", "dependencies": []},
        ],
    },
}


class CompositionTests(unittest.TestCase):
    def evaluate(self, lock=LOCK, metadata=None):
        return inventory_scope("Cargo.lock", lock, MANIFEST,
                               copy.deepcopy(METADATA) if metadata is None else metadata)

    def test_locked_and_resolved_counts_are_distinct(self):
        scope = self.evaluate()
        self.assertEqual(scope["locked_packages"], 3)
        self.assertEqual(scope["resolved_packages"], 2)
        items = {item["name"]: item for item in scope["components"]}
        self.assertIsNone(items["unused"]["resolved_dependencies"])
        self.assertEqual(items["dep"]["resolved_dependencies"], [])
        self.assertEqual(items["sample"]["resolved_dependencies"], ["dep@1.0.0:registry"])

    def test_reordering_and_cargo_id_change_do_not_change_evidence(self):
        metadata = copy.deepcopy(METADATA)
        for package in metadata["packages"]:
            package["id"] += "-different"
        for node in metadata["resolve"]["nodes"]:
            node["id"] += "-different"
            node["dependencies"] = [value + "-different" for value in node["dependencies"]]
        metadata["resolve"]["root"] += "-different"
        metadata["workspace_members"] = [metadata["resolve"]["root"]]
        metadata["packages"].reverse()
        metadata["resolve"]["nodes"].reverse()
        self.assertEqual(serialize(self.evaluate()), serialize(self.evaluate(metadata=metadata)))

    def test_missing_checksum_rejected(self):
        with self.assertRaisesRegex(ValueError, "SHA-256"):
            self.evaluate(LOCK.replace(b'checksum = "' + b'a' * 64 + b'"', b''))

    def test_missing_and_ambiguous_dependency_rejected(self):
        with self.assertRaisesRegex(ValueError, "Missing or ambiguous"):
            self.evaluate(LOCK.replace(b'dependencies = ["dep"]', b'dependencies = ["missing"]'))
        with self.assertRaisesRegex(ValueError, "Missing or ambiguous"):
            self.evaluate(LOCK.replace(b'name = "unused"', b'name = "dep"'))

    def test_metadata_package_outside_lock_rejected(self):
        metadata = copy.deepcopy(METADATA)
        metadata["packages"][1]["version"] = "9.0.0"
        with self.assertRaisesRegex(ValueError, "not in the lock"):
            self.evaluate(metadata=metadata)

    def test_metadata_edge_outside_lock_rejected(self):
        metadata = copy.deepcopy(METADATA)
        metadata["resolve"]["nodes"][1]["dependencies"] = ["root-absolute-path"]
        with self.assertRaisesRegex(ValueError, "edge absent"):
            self.evaluate(metadata=metadata)

    def test_incomplete_graph_rejected(self):
        metadata = copy.deepcopy(METADATA)
        metadata["resolve"]["nodes"].pop()
        with self.assertRaisesRegex(ValueError, "Incomplete metadata"):
            self.evaluate(metadata=metadata)

    def test_unknown_source_and_duplicate_identity_rejected(self):
        with self.assertRaisesRegex(ValueError, "Unsupported dependency source"):
            self.evaluate(LOCK.replace(REGISTRY.encode(), b"git+https://example.invalid/repo"))
        duplicate = LOCK + LOCK[LOCK.index(b'[[package]]\nname = "unused"'):]
        with self.assertRaisesRegex(ValueError, "Duplicate locked package"):
            self.evaluate(duplicate)

    def test_report_directory_contract(self):
        self.assertEqual(report_directory("Cargo.lock"), "product")
        self.assertEqual(report_directory("tools/repository-audit/Cargo.lock"),
                         "tools_repository-audit")
        for path in ("/Cargo.lock", "../Cargo.lock", "other.txt"):
            with self.subTest(path=path), self.assertRaises(ValueError):
                report_directory(path)


if __name__ == "__main__":
    unittest.main()
