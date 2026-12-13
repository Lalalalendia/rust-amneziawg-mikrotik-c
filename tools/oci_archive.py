#!/usr/bin/env python3
"""Build a single-platform OCI development archive using the C reference layout."""
import argparse
import gzip
import json
from pathlib import Path

from classic_archive import PLATFORMS, REPOSITORY, check_elf, encode, sha, tar_bytes

MANIFEST = "application/vnd.oci.image.manifest.v1+json"
CONFIG = "application/vnd.oci.image.config.v1+json"
LAYER = "application/vnd.oci.image.layer.v1.tar+gzip"
INDEX = "application/vnd.oci.image.index.v1+json"


def descriptor(data, media_type):
    return {"mediaType": media_type, "digest": "sha256:" + sha(data), "size": len(data)}


def archive(binary, target, epoch):
    check_elf(binary, target)
    arch, variant, _, _ = PLATFORMS[target]
    platform = {"architecture": arch, "os": "linux"}
    if variant:
        platform["variant"] = variant
    layer = tar_bytes([("awg-proxy", binary, 0o755),
                       ("etc/resolv.conf", b"", 0o644)], epoch)
    compressed = gzip.compress(layer, compresslevel=9, mtime=0)
    config = encode({
        **platform,
        "config": {"Entrypoint": ["/awg-proxy"],
                   "Labels": {"org.opencontainers.image.title": REPOSITORY}},
        "rootfs": {"type": "layers", "diff_ids": ["sha256:" + sha(layer)]},
    })
    manifest = encode({
        "schemaVersion": 2, "mediaType": MANIFEST,
        "config": descriptor(config, CONFIG),
        "layers": [descriptor(compressed, LAYER)],
    })
    index = encode({
        "schemaVersion": 2, "mediaType": INDEX,
        "manifests": [{**descriptor(manifest, MANIFEST), "platform": platform,
                       "annotations": {"org.opencontainers.image.ref.name": "development"}}],
    })
    entries = [("oci-layout", encode({"imageLayoutVersion": "1.0.0"}), 0o644),
               ("index.json", index, 0o644)]
    entries.extend(("blobs/sha256/" + sha(data), data, 0o644)
                   for data in (config, manifest, compressed))
    result = gzip.compress(tar_bytes(entries, epoch), compresslevel=9, mtime=0)
    return result, {
        "target": target, "platform": platform, "binary_sha256": sha(binary),
        "config_sha256": sha(config), "manifest_sha256": sha(manifest),
        "layer_sha256": sha(compressed), "layer_diff_id": sha(layer),
        "archive_sha256": sha(result), "archive_bytes": len(result),
        "status": "development-only",
    }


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
    print("OCI development archive:", report["archive_sha256"])


if __name__ == "__main__":
    main()
