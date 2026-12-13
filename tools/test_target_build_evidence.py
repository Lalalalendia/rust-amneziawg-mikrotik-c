"""Offline controls for build evidence without invoking a compiler."""
import copy
import tempfile
import unittest
from pathlib import Path

from target_build_evidence import binary_evidence, build_inventory, digest


class BuildEvidenceTests(unittest.TestCase):
    def setUp(self):
        self.binary = Path("/sample/target/release/awg-proxy")
        self.root = "sample@0.1.0:local"
        self.dep = "dep@1.2.3:registry"
        self.metadata = {"packages": [
            {"id": "local", "name": "sample", "version": "0.1.0", "source": None},
            {"id": "registry", "name": "dep", "version": "1.2.3",
             "source": "registry+https://github.com/rust-lang/crates.io-index"},
        ]}
        self.scope = {"root": self.root, "components": [
            {"id": self.root, "resolved_dependencies": [self.dep]},
            {"id": self.dep, "resolved_dependencies": []},
        ]}
        self.messages = [
            {"reason": "compiler-artifact", "package_id": "registry",
             "target": {"name": "dep", "kind": ["lib"]}, "features": ["z", "a"],
             "profile": {"test": False}, "executable": None},
            {"reason": "compiler-artifact", "package_id": "local",
             "target": {"name": "awg-proxy", "kind": ["bin"]}, "features": [],
             "profile": {"test": False}, "executable": str(self.binary)},
            {"reason": "build-finished", "success": True},
        ]

    def evaluate(self, messages=None):
        return build_inventory(self.metadata, self.messages if messages is None else messages,
                               self.scope, self.binary)

    def test_artifacts_are_normalized(self):
        result = self.evaluate()
        self.assertEqual(len(result), 2)
        self.assertEqual(result[0]["features"], ["a", "z"])
        self.assertEqual(result, self.evaluate(list(reversed(self.messages))))

    def test_unknown_package_rejected(self):
        messages = copy.deepcopy(self.messages)
        messages[0]["package_id"] = "other"
        with self.assertRaisesRegex(ValueError, "absent from resolved graph"):
            self.evaluate(messages)

    def test_failed_or_missing_completion_rejected(self):
        messages = copy.deepcopy(self.messages)
        messages[-1]["success"] = False
        with self.assertRaisesRegex(ValueError, "did not succeed"):
            self.evaluate(messages)
        with self.assertRaisesRegex(ValueError, "completion/executable"):
            self.evaluate(self.messages[:-1])

    def test_wrong_executable_rejected(self):
        messages = copy.deepcopy(self.messages)
        messages[1]["executable"] = "/wrong/awg-proxy"
        with self.assertRaisesRegex(ValueError, "Unexpected executable"):
            self.evaluate(messages)

    def test_duplicate_executable_rejected(self):
        with self.assertRaisesRegex(ValueError, "completion/executable"):
            self.evaluate(self.messages + [self.messages[1]])

    def test_test_profile_rejected(self):
        messages = copy.deepcopy(self.messages)
        messages[0]["profile"]["test"] = True
        with self.assertRaisesRegex(ValueError, "test-profile"):
            self.evaluate(messages)

    def test_binary_size_and_hash(self):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "awg-proxy"
            data = b"\x7fELFexample"
            path.write_bytes(data)
            checksum = digest(data) + "  target/release/awg-proxy"
            self.assertEqual(binary_evidence(path, str(len(data)), checksum)["sha256"], digest(data))
            with self.assertRaisesRegex(ValueError, "size differs"):
                binary_evidence(path, "1", checksum)
            path.write_bytes(b"\x7fELFchanged")
            with self.assertRaisesRegex(ValueError, "checksum differs"):
                binary_evidence(path, str(len(data)), checksum)

    def test_non_elf_rejected(self):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "awg-proxy"
            path.write_bytes(b"not ELF")
            with self.assertRaisesRegex(ValueError, "ELF signature"):
                binary_evidence(path, "7", "")


if __name__ == "__main__":
    unittest.main()
