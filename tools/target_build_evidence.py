#!/usr/bin/env python3
"""Bind a successful development build and smoke test to its exact inputs."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import tomllib

from dependency_composition import git, inventory_scope, identity, package_id, require, serialize

TARGETS = {
    "x86_64-unknown-linux-musl": "native",
    "aarch64-unknown-linux-musl": "cortex-a53",
    "armv7-unknown-linux-musleabihf": "cortex-a7",
    "armv5te-unknown-linux-musleabi": "arm926",
}


def digest(data):
    return hashlib.sha256(data).hexdigest()


def build_inventory(metadata, messages, scope, binary):
    ids = {pkg["id"]: package_id(identity(pkg)) for pkg in metadata["packages"]}
    require(len(ids) == len(metadata["packages"]), "Duplicate metadata package ID")
    resolved = {item["id"] for item in scope["components"]
                if item["resolved_dependencies"] is not None}
    observed = set()
    binaries = 0
    finished = 0
    for message in messages:
        reason = message["reason"]
        if reason == "build-finished":
            require(message["success"] is True, "Cargo build did not succeed")
            finished += 1
        if reason != "compiler-artifact":
            continue
        package = ids.get(message["package_id"])
        require(package in resolved, "Compiler artifact package absent from resolved graph")
        target = message["target"]
        kinds = tuple(sorted(target["kind"]))
        features = tuple(sorted(message["features"]))
        require(not message["profile"]["test"], "Unexpected test-profile artifact")
        observed.add((package, target["name"], kinds, features))
        executable = message.get("executable")
        if executable is not None:
            require(package == scope["root"] and kinds == ("bin",)
                    and target["name"] == "awg-proxy"
                    and Path(executable).resolve() == binary.resolve(),
                    "Unexpected executable artifact")
            binaries += 1
    require(finished == 1 and binaries == 1, "Missing or duplicate build completion/executable")
    return [{"package": package, "target_name": name, "target_kinds": list(kinds),
             "features": list(features)}
            for package, name, kinds, features in sorted(observed)]


def binary_evidence(binary, recorded_size, recorded_hash):
    require(binary.is_file() and not binary.is_symlink(), "Invalid binary path")
    data = binary.read_bytes()
    require(len(data) > 0 and data[:4] == b"\x7fELF", "Missing ELF signature")
    sha = digest(data)
    require(recorded_size.strip() == str(len(data)), "Executable size differs")
    match = re.fullmatch(r"([0-9a-f]{64}) [ *](.+)", recorded_hash.strip())
    require(match is not None and match[1] == sha, "Executable checksum differs")
    require(Path(match[2]).name == "awg-proxy", "Unexpected checksum filename")
    return {"name": "awg-proxy", "bytes": len(data), "sha256": sha}


def read_input(root, name):
    path = root / name
    require(path.is_file() and not path.is_symlink(), "Invalid tracked input: " + name)
    data = path.read_bytes()
    require(data == git(root, "show", "HEAD:" + name), "Input differs from HEAD: " + name)
    return data


def inventory(root, evidence, temporary, target, cpu):
    require(TARGETS.get(target) == cpu, "Unexpected target/CPU combination")
    revision = git(root, "rev-parse", "HEAD").decode("ascii").strip()
    require(bool(re.fullmatch(r"[a-f0-9]{40}", revision)), "Invalid Git revision")
    require(not git(root, "status", "--porcelain", "--untracked-files=no"),
            "Tracked worktree differs from HEAD")
    require(not git(root, "ls-files", "--others", "--exclude-standard", "--",
                    "src", "build.rs", "Cargo.toml", "Cargo.lock", ".cargo"),
            "Untracked build input")
    require((evidence / "revision").read_text().strip() == revision, "Revision differs")
    require((evidence / "platform").read_text().strip() == target + " " + cpu,
            "Platform differs")
    compiler = (evidence / "compiler").read_text().splitlines()
    require("release: 1.100.1" in compiler, "Unexpected compiler version")
    require(any(re.fullmatch(r"commit-hash: [a-f0-9]{40}", line) for line in compiler),
            "Compiler commit missing")
    lock = read_input(root, "Cargo.lock")
    manifest = read_input(root, "Cargo.toml")
    metadata = json.loads((temporary / "metadata.json").read_text())
    scope = inventory_scope("Cargo.lock", lock, tomllib.loads(manifest.decode()), metadata)
    scope["manifest_sha256"] = digest(manifest)
    binary = root / "target" / target / "release" / "awg-proxy"
    messages = [json.loads(line) for line in
                (temporary / "build.jsonl").read_text().splitlines() if line.strip()]
    units = build_inventory(metadata, messages, scope, binary)
    elf = binary_evidence(binary, (evidence / "bytes").read_text(),
                          (evidence / "sha256").read_text())
    require(len(re.findall(r"^test result: ok\.", (evidence / "tests.txt").read_text(),
                           flags=re.MULTILINE)) == 9, "Incomplete smoke test evidence")
    return {
        "schema": "awg-target-build-evidence-v1",
        "revision": revision, "target": target, "cpu_selector": cpu,
        "compiler": compiler, "profile": "release", "binary": elf,
        "dependency_scope": scope,
        "metadata_query": "cargo metadata --locked --filter-platform TARGET",
        "compiler_artifacts": units,
        "binary_membership": "not-established",
        "binary_uploaded": False,
        "smoke_test_groups": 9,
        "status": "development-smoke-only",
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", required=True, type=Path)
    parser.add_argument("--evidence", required=True, type=Path)
    parser.add_argument("--temporary", required=True, type=Path)
    parser.add_argument("--target", required=True)
    parser.add_argument("--cpu", required=True)
    args = parser.parse_args()
    output = args.evidence / "build-manifest.json"
    output.unlink(missing_ok=True)
    report = inventory(args.root.resolve(), args.evidence, args.temporary, args.target, args.cpu)
    output.write_text(serialize(report), encoding="utf-8")
    print("Target build evidence:", args.target, report["binary"]["sha256"])


if __name__ == "__main__":
    main()
