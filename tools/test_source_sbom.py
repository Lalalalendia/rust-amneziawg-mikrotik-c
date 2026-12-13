"""Offline controls for the scoped source BOM conversion."""
import copy
import json
import unittest

from dependency_composition import REGISTRY
from source_sbom import render


def report():
    def scope(path, name):
        root = name + "@0.1.0:local"
        dep = "dep@1.2.3:registry"
        unused = "unused@2.0.0:registry"
        return {
            "lockfile": path, "lock_sha256": "a" * 64, "manifest_sha256": "b" * 64,
            "root": root, "locked_packages": 3, "resolved_packages": 2,
            "components": [
                {"id": root, "name": name, "version": "0.1.0", "source": None,
                 "checksum_sha256": None, "locked_dependencies": [dep, unused],
                 "resolved_dependencies": [dep]},
                {"id": dep, "name": "dep", "version": "1.2.3", "source": REGISTRY,
                 "checksum_sha256": "c" * 64, "locked_dependencies": [],
                 "resolved_dependencies": []},
                {"id": unused, "name": "unused", "version": "2.0.0", "source": REGISTRY,
                 "checksum_sha256": "d" * 64, "locked_dependencies": [],
                 "resolved_dependencies": None},
            ],
        }
    return {"schema": "cargo-composition-v1", "revision": "e" * 40, "scopes": [
        scope("Cargo.lock", "product"),
        scope("tools/repository-audit/Cargo.lock", "scanner"),
    ]}


class SourceBomTests(unittest.TestCase):
    def test_scopes_and_root(self):
        result = render(report())
        self.assertEqual(set(result), {"product.cdx.json", "repository-audit.cdx.json"})
        for filename, root in (("product.cdx.json", "product"),
                               ("repository-audit.cdx.json", "scanner")):
            bom = json.loads(result[filename])
            self.assertEqual(bom["bomFormat"], "CycloneDX")
            self.assertEqual(bom["specVersion"], "1.6")
            self.assertEqual(bom["metadata"]["component"]["name"], root)
            self.assertEqual(len(bom["components"]), 2)
            self.assertEqual(len(bom["dependencies"]), 3)

    def test_locked_only_entries_and_archive_hash(self):
        bom = json.loads(render(report())["product.cdx.json"])
        dep, unused = bom["components"]
        self.assertEqual(dep["purl"], "pkg:cargo/dep@1.2.3")
        self.assertEqual(dep["hashes"], [{"alg": "SHA-256", "content": "c" * 64}])
        self.assertIn({"name": "awg:cargo-metadata-resolved", "value": "false"},
                      unused["properties"])
        self.assertIn({"name": "awg:binary-membership", "value": "not-established"},
                      bom["metadata"]["properties"])

    def test_reordering_does_not_change_bom_bytes(self):
        original = report()
        changed = copy.deepcopy(original)
        changed["scopes"].reverse()
        for scope in changed["scopes"]:
            scope["components"].reverse()
            for item in scope["components"]:
                item["locked_dependencies"].reverse()
        self.assertEqual(render(original), render(changed))

    def test_unknown_scope_rejected(self):
        value = report()
        value["scopes"][1]["lockfile"] = "unreviewed/Cargo.lock"
        with self.assertRaisesRegex(ValueError, "Unexpected source BOM scopes"):
            render(value)

    def test_unknown_edge_rejected(self):
        value = report()
        value["scopes"][0]["components"][0]["locked_dependencies"].append("missing")
        with self.assertRaisesRegex(ValueError, "Invalid locked dependency edge"):
            render(value)

    def test_corrupted_identity_or_checksum_rejected(self):
        for key, changed in (("id", "other"), ("checksum_sha256", "bad")):
            value = report()
            value["scopes"][0]["components"][1][key] = changed
            if key == "id":
                value["scopes"][0]["components"][0]["locked_dependencies"][0] = changed
                value["scopes"][0]["components"][0]["resolved_dependencies"][0] = changed
            with self.subTest(key=key), self.assertRaises(ValueError):
                render(value)

    def test_missing_root_or_digest_rejected(self):
        for field in ("root", "lock_sha256", "manifest_sha256"):
            value = report()
            value["scopes"][0][field] = "bad"
            with self.subTest(field=field), self.assertRaises(ValueError):
                render(value)


if __name__ == "__main__":
    unittest.main()
