"""Offline structural and negative controls for classic archive generation."""
import gzip
import io
import json
import struct
import tarfile
import unittest

from classic_archive import PLATFORMS, archive, sha


def fake_elf(target):
    _, _, cls, machine = PLATFORMS[target]
    data = bytearray(64)
    data[:6] = b"\x7fELF" + bytes([cls, 1])
    struct.pack_into("<H", data, 18, machine)
    return bytes(data)


def members(data):
    with tarfile.open(fileobj=io.BytesIO(data), mode="r:") as tar:
        return {member.name: (tar.extractfile(member).read(), member)
                for member in tar.getmembers()}


class ClassicArchiveTests(unittest.TestCase):
    def test_reference_layout_all_targets(self):
        for target, (arch, variant, _, _) in PLATFORMS.items():
            with self.subTest(target=target):
                binary = fake_elf(target)
                data, report = archive(binary, target, 100)
                outer = members(gzip.decompress(data))
                manifest = json.loads(outer["manifest.json"][0])[0]
                self.assertEqual(len(outer), 6)
                config_bytes = outer[manifest["Config"]][0]
                self.assertEqual(manifest["Config"], sha(config_bytes) + ".json")
                config = json.loads(config_bytes)
                self.assertEqual(config["architecture"], arch)
                self.assertEqual(config.get("variant"), variant)
                self.assertEqual(config["config"]["Entrypoint"], ["/awg-proxy"])
                layer = outer[manifest["Layers"][0]][0]
                self.assertEqual(config["rootfs"]["diff_ids"], ["sha256:" + sha(layer)])
                files = members(layer)
                self.assertEqual(set(files), {"awg-proxy"})
                self.assertEqual(files["awg-proxy"][0], binary)
                self.assertEqual(files["awg-proxy"][1].mode, 0o755)
                self.assertEqual(files["awg-proxy"][1].uid, 0)
                self.assertEqual(report["archive_sha256"], sha(data))
                self.assertEqual(report["binary_sha256"], sha(binary))

    def test_repeat_archive_bytes(self):
        target = "x86_64-unknown-linux-musl"
        self.assertEqual(archive(fake_elf(target), target, 100),
                         archive(fake_elf(target), target, 100))

    def test_wrong_elf_rejected(self):
        with self.assertRaisesRegex(ValueError, "Unexpected ELF"):
            archive(b"not elf", "x86_64-unknown-linux-musl", 100)
        with self.assertRaisesRegex(ValueError, "Unexpected ELF"):
            archive(fake_elf("x86_64-unknown-linux-musl"),
                    "aarch64-unknown-linux-musl", 100)

    def test_binary_changes_digest(self):
        target = "x86_64-unknown-linux-musl"
        first, _ = archive(fake_elf(target), target, 100)
        second, _ = archive(fake_elf(target) + b"x", target, 100)
        self.assertNotEqual(first, second)


if __name__ == "__main__":
    unittest.main()
