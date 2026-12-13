#!/usr/bin/env python3
"""Verify independently copied OCI blobs against the generated report."""
import argparse
import gzip
import json
from pathlib import Path
import tarfile
import io

from classic_archive import sha


def verify(report, copied):
    manifest = (copied / "manifest.json").read_bytes()
    if sha(manifest) != report["manifest_sha256"]:
        raise ValueError("Copied manifest digest differs")
    graph = json.loads(manifest)
    if len(graph["layers"]) != 1:
        raise ValueError("Unexpected copied layer count")
    config = (copied / report["config_sha256"]).read_bytes()
    layer = (copied / report["layer_sha256"]).read_bytes()
    for data, desc, expected in ((config, graph["config"], report["config_sha256"]),
                                 (layer, graph["layers"][0], report["layer_sha256"])):
        if (sha(data) != expected or desc["digest"] != "sha256:" + expected
                or desc["size"] != len(data)):
            raise ValueError("Copied blob digest/size differs")
    info = json.loads(config)
    if any(info.get(k) != v for k, v in report["platform"].items()):
        raise ValueError("Copied platform differs")
    if info["config"]["Entrypoint"] != ["/awg-proxy"]:
        raise ValueError("Copied entrypoint differs")
    raw = gzip.decompress(layer)
    if (sha(raw) != report["layer_diff_id"]
            or info["rootfs"]["diff_ids"] != ["sha256:" + sha(raw)]):
        raise ValueError("Copied diff ID differs")
    with tarfile.open(fileobj=io.BytesIO(raw), mode="r:") as tar:
        files = tar.getmembers()
        if len(files) != 2 or {entry.name for entry in files} != {"awg-proxy", "etc/resolv.conf"}:
            raise ValueError("Unexpected OCI layer members")
        binary = tar.getmember("awg-proxy")
        resolver = tar.getmember("etc/resolv.conf")
        if (not binary.isfile() or binary.mode != 0o755
                or sha(tar.extractfile(binary).read()) != report["binary_sha256"]
                or not resolver.isfile() or resolver.size != 0):
            raise ValueError("Copied layer content differs")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--report", required=True, type=Path)
    parser.add_argument("--copied", required=True, type=Path)
    args = parser.parse_args()
    verify(json.loads(args.report.read_text()), args.copied)
    print("Independent OCI copy digest and layer verification SUCCESS")


if __name__ == "__main__":
    main()
