#!/usr/bin/env python3
"""Build a deterministic classic Docker archive for a development scaffold."""
import argparse
import gzip
import hashlib
import io
import json
from pathlib import Path
import struct
import tarfile

PLATFORMS = {
    "x86_64-unknown-linux-musl": ("amd64", None, 2, 62),
    "aarch64-unknown-linux-musl": ("arm64", None, 2, 183),
    "armv7-unknown-linux-musleabihf": ("arm", "v7", 1, 40),
    "armv5te-unknown-linux-musleabi": ("arm", "v5", 1, 40),
}
REPOSITORY = "awg-proxy-development"


def sha(data):
    return hashlib.sha256(data).hexdigest()


def encode(value):
    return json.dumps(value, sort_keys=True, separators=(",", ":")).encode()


def check_elf(data, target):
    _, _, elf_class, machine = PLATFORMS[target]
    if (len(data) < 52 or data[:4] != b"\x7fELF" or data[4] != elf_class
            or data[5] != 1 or struct.unpack_from("<H", data, 18)[0] != machine):
        raise ValueError("Unexpected ELF family/class")


def tar_bytes(entries, epoch):
    buffer = io.BytesIO()
    with tarfile.open(fileobj=buffer, mode="w", format=tarfile.USTAR_FORMAT) as tar:
        for name, data, mode in sorted(entries):
            item = tarfile.TarInfo(name)
            item.size, item.mode, item.mtime = len(data), mode, epoch
            item.uid = item.gid = 0
            tar.addfile(item, io.BytesIO(data))
    return buffer.getvalue()


def archive(binary, target, epoch):
    check_elf(binary, target)
    arch, variant, _, _ = PLATFORMS[target]
    layer = tar_bytes([("awg-proxy", binary, 0o755)], epoch)
    layer_id = sha(layer)
    config = {
        "architecture": arch, "os": "linux",
        "config": {"Entrypoint": ["/awg-proxy"],
                   "Labels": {"org.opencontainers.image.title": REPOSITORY}},
        "rootfs": {"type": "layers", "diff_ids": ["sha256:" + layer_id]},
    }
    if variant:
        config["variant"] = variant
    config_bytes = encode(config)
    config_id = sha(config_bytes)
    tag = target
    manifest = [{"Config": config_id + ".json",
                 "RepoTags": [REPOSITORY + ":" + tag],
                 "Layers": [layer_id + "/layer.tar"]}]
    entries = [
        (config_id + ".json", config_bytes, 0o644),
        ("manifest.json", encode(manifest), 0o644),
        ("repositories", encode({REPOSITORY: {tag: config_id}}), 0o644),
        (layer_id + "/layer.tar", layer, 0o644),
        (layer_id + "/VERSION", b"1.0\n", 0o644),
        (layer_id + "/json", encode({"id": layer_id}), 0o644),
    ]
    result = gzip.compress(tar_bytes(entries, epoch), compresslevel=9, mtime=0)
    return result, {"target": target, "architecture": arch, "variant": variant,
                    "tag": REPOSITORY + ":" + tag, "binary_sha256": sha(binary),
                    "layer_sha256": layer_id, "config_sha256": config_id,
                    "archive_sha256": sha(result), "archive_bytes": len(result),
                    "status": "development-only"}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--target", required=True, choices=PLATFORMS)
    parser.add_argument("--binary", required=True, type=Path)
    parser.add_argument("--epoch", required=True, type=int)
    parser.add_argument("--output", required=True, type=Path)
    parser.add_argument("--report", required=True, type=Path)
    args = parser.parse_args()
    args.report.unlink(missing_ok=True)
    args.output.unlink(missing_ok=True)
    data, report = archive(args.binary.read_bytes(), args.target, args.epoch)
    args.output.write_bytes(data)
    args.report.write_text(json.dumps(report, indent=2, sort_keys=True) + "\n")
    print("Classic development archive:", report["archive_sha256"])


if __name__ == "__main__":
    main()
