"""Offline structural and negative controls for OCI archive generation."""
import gzip
import json
import unittest

from classic_archive import PLATFORMS, sha
from oci_archive import CONFIG, INDEX, LAYER, MANIFEST, archive
from test_classic_archive import fake_elf, members


class OciArchiveTests(unittest.TestCase):
    def blob(self, files, descriptor, media_type):
        self.assertEqual(descriptor["mediaType"], media_type)
        digest = descriptor["digest"]
        self.assertTrue(digest.startswith("sha256:"))
        data = files["blobs/sha256/" + digest[7:]][0]
        self.assertEqual(sha(data), digest[7:])
        self.assertEqual(len(data), descriptor["size"])
        return data

    def test_graph_and_files_all_platforms(self):
        for target, (arch, variant, _, _) in PLATFORMS.items():
            with self.subTest(target=target):
                binary = fake_elf(target)
                data, report = archive(binary, target, 100)
                files = members(gzip.decompress(data))
                self.assertEqual(len(files), 5)
                self.assertEqual(json.loads(files["oci-layout"][0]),
                                 {"imageLayoutVersion": "1.0.0"})
                index = json.loads(files["index.json"][0])
                self.assertEqual(index["mediaType"], INDEX)
                self.assertEqual(len(index["manifests"]), 1)
                item = index["manifests"][0]
                self.assertEqual(item["platform"]["architecture"], arch)
                self.assertEqual(item["platform"].get("variant"), variant)
                manifest = json.loads(self.blob(files, item, MANIFEST))
                config = json.loads(self.blob(files, manifest["config"], CONFIG))
                self.assertEqual(config["config"]["Entrypoint"], ["/awg-proxy"])
                self.assertEqual(config["architecture"], arch)
                self.assertEqual(config.get("variant"), variant)
                self.assertEqual(len(manifest["layers"]), 1)
                layer = gzip.decompress(self.blob(files, manifest["layers"][0], LAYER))
                self.assertEqual(config["rootfs"]["diff_ids"], ["sha256:" + sha(layer)])
                root = members(layer)
                self.assertEqual(set(root), {"awg-proxy", "etc/resolv.conf"})
                self.assertEqual(root["awg-proxy"][0], binary)
                self.assertEqual(root["awg-proxy"][1].mode, 0o755)
                self.assertEqual(root["etc/resolv.conf"][0], b"")
                self.assertEqual(report["archive_sha256"], sha(data))
                self.assertEqual(report["binary_sha256"], sha(binary))

    def test_repeated_archive_bytes(self):
        target = "aarch64-unknown-linux-musl"
        self.assertEqual(archive(fake_elf(target), target, 100),
                         archive(fake_elf(target), target, 100))

    def test_changed_binary_changes_graph(self):
        target = "x86_64-unknown-linux-musl"
        _, before = archive(fake_elf(target), target, 100)
        _, after = archive(fake_elf(target) + b"x", target, 100)
        for key in ("binary_sha256", "layer_sha256", "config_sha256",
                    "manifest_sha256", "archive_sha256"):
            self.assertNotEqual(before[key], after[key])

    def test_wrong_elf_rejected(self):
        with self.assertRaisesRegex(ValueError, "Unexpected ELF"):
            archive(fake_elf("x86_64-unknown-linux-musl"),
                    "armv7-unknown-linux-musleabihf", 100)


if __name__ == "__main__":
    unittest.main()
