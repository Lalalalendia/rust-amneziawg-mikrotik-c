#!/usr/bin/env python3
"""Deterministic, scoped inventory of the already audited Cargo inputs."""
import argparse
import hashlib
import json
from pathlib import Path, PurePosixPath
import re
import subprocess
import tomllib

REGISTRY = "registry+https://github.com/rust-lang/crates.io-index"
IDENTIFIER = re.compile(r"[A-Za-z0-9_-]+")
SELECTOR = re.compile(r"([A-Za-z0-9_-]+)(?: (\S+)(?: \(([^)]+)\))?)?")


def require(condition, message):
    if not condition:
        raise ValueError(message)


def identity(package):
    name, version = package["name"], package["version"]
    source = package.get("source")
    require(isinstance(name, str) and IDENTIFIER.fullmatch(name), "Invalid package name")
    require(isinstance(version, str) and bool(re.fullmatch(r"[A-Za-z0-9.+-]+", version)),
            "Invalid package version")
    require(source is None or source == REGISTRY, "Unsupported dependency source")
    return name, version, source


def package_id(key):
    name, version, source = key
    return f"{name}@{version}:{'local' if source is None else 'registry'}"


def resolve_selector(selector, keys):
    match = SELECTOR.fullmatch(selector)
    require(match is not None, "Unsupported lock dependency selector")
    name, version, source = match.groups()
    candidates = [
        key for key in keys if key[0] == name
        and (version is None or key[1] == version)
        and (source is None or key[2] == source)
    ]
    require(len(candidates) == 1, f"Missing or ambiguous locked dependency: {name}")
    return candidates[0]


def lock_components(lock_bytes, manifest):
    lock = tomllib.loads(lock_bytes.decode("utf-8"))
    require(lock.get("version") == 4, "Unsupported Cargo lock format")
    packages = lock.get("package", [])
    require(bool(packages), "Empty package inventory")
    by_key = {}
    for package in packages:
        key = identity(package)
        require(key not in by_key, "Duplicate locked package identity")
        checksum = package.get("checksum")
        if key[2] is None:
            require(checksum is None, "Unexpected local package checksum")
        else:
            require(isinstance(checksum, str) and re.fullmatch(r"[0-9a-f]{64}", checksum),
                    "Registry package lacks a valid SHA-256 checksum")
        by_key[key] = package
    root_key = (manifest["package"]["name"], manifest["package"]["version"], None)
    require([key for key in by_key if key[2] is None] == [root_key],
            "Unexpected local package inventory")
    components = {}
    for key, package in by_key.items():
        edges = [resolve_selector(value, by_key) for value in package.get("dependencies", [])]
        require(len(edges) == len(set(edges)), "Duplicate locked dependency edge")
        name, version, source = key
        components[key] = {
            "id": package_id(key), "name": name, "version": version,
            "source": source, "checksum_sha256": package.get("checksum"),
            "locked_dependencies": sorted(package_id(edge) for edge in edges),
        }
    return components, root_key


def reconcile_metadata(components, root_key, metadata):
    """Check all resolved packages and edges against the lock; allow lock-only packages."""
    ids = {}
    seen = set()
    for package in metadata["packages"]:
        key = identity(package)
        cargo_id = package["id"]
        require(key in components, "Resolved package is not in the lock")
        require(cargo_id not in ids and key not in seen, "Duplicate metadata package")
        ids[cargo_id] = key
        seen.add(key)
    resolved = metadata["resolve"]
    root_id = resolved["root"]
    require(ids.get(root_id) == root_key and metadata["workspace_members"] == [root_id],
            "Unexpected metadata workspace root")
    nodes = {}
    for node in resolved["nodes"]:
        node_id = node["id"]
        require(node_id in ids and node_id not in nodes, "Unexpected metadata graph node")
        dependencies = node["dependencies"]
        require(len(dependencies) == len(set(dependencies)), "Duplicate metadata edge")
        require(all(edge in ids for edge in dependencies), "Unresolved metadata dependency")
        edges = sorted(package_id(ids[edge]) for edge in dependencies)
        component = components[ids[node_id]]
        require(set(edges) <= set(component["locked_dependencies"]),
                "Resolved dependency edge absent from lock")
        nodes[node_id] = edges
    require(set(ids) == set(nodes), "Incomplete metadata graph")
    for component in components.values():
        component["resolved_dependencies"] = None
    for cargo_id, edges in nodes.items():
        components[ids[cargo_id]]["resolved_dependencies"] = edges
    return len(nodes)


def inventory_scope(path, lock_bytes, manifest, metadata):
    components, root_key = lock_components(lock_bytes, manifest)
    resolved_count = reconcile_metadata(components, root_key, metadata)
    return {
        "lockfile": path, "lock_sha256": hashlib.sha256(lock_bytes).hexdigest(),
        "root": package_id(root_key),
        "locked_packages": len(components), "resolved_packages": resolved_count,
        "components": sorted(components.values(), key=lambda item: item["id"]),
    }


def git(root, *args):
    return subprocess.check_output(["git", "-C", str(root), *args], timeout=30)


def report_directory(lockfile):
    path = PurePosixPath(lockfile)
    require(not path.is_absolute() and ".." not in path.parts and path.name == "Cargo.lock",
            "Invalid tracked lockfile path")
    return "product" if path.parent == PurePosixPath(".") else str(path.parent).replace("/", "_")


def inventory(root, evidence):
    revision = git(root, "rev-parse", "HEAD").decode("ascii").strip()
    require(bool(re.fullmatch(r"[0-9a-f]{40}", revision)), "Invalid Git revision")
    tracked = git(root, "ls-files", "-z", "--", "Cargo.lock", "*/Cargo.lock")
    require(tracked and tracked == (evidence / "locks.bin").read_bytes(),
            "Audited lock list differs from tracked inventory")
    paths = sorted(entry.decode("utf-8") for entry in tracked.split(b"\0") if entry)
    require(len(paths) == len(set(paths)), "Duplicate lock inventory entry")
    require(len({report_directory(path) for path in paths}) == len(paths),
            "Audit scope directory collision")
    scopes = []
    for path in paths:
        lockfile = root / path
        require(lockfile.is_file() and not lockfile.is_symlink(), "Invalid tracked lockfile")
        snapshot = evidence / report_directory(path)
        lock_bytes = lockfile.read_bytes()
        require(lock_bytes == git(root, "show", f"HEAD:{path}"),
                "Lockfile differs from checked-in revision")
        require(lock_bytes == (snapshot / "Cargo.lock").read_bytes(),
                "Audited lock snapshot differs")
        manifest_path = lockfile.with_name("Cargo.toml")
        manifest_bytes = manifest_path.read_bytes()
        relative = manifest_path.relative_to(root).as_posix()
        require(manifest_bytes == git(root, "show", f"HEAD:{relative}"),
                "Manifest differs from checked-in revision")
        manifest = tomllib.loads(manifest_bytes.decode("utf-8"))
        metadata = json.loads((snapshot / "metadata.json").read_text(encoding="utf-8"))
        scope = inventory_scope(path, lock_bytes, manifest, metadata)
        scope["manifest_sha256"] = hashlib.sha256(manifest_bytes).hexdigest()
        scopes.append(scope)
    return {"schema": "cargo-composition-v1", "revision": revision, "scopes": scopes}


def serialize(report):
    return json.dumps(report, indent=2, sort_keys=True, ensure_ascii=True) + "\n"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, required=True)
    parser.add_argument("--evidence", type=Path, required=True)
    args = parser.parse_args()
    evidence = args.evidence.resolve()
    target = evidence / "composition.json"
    target.unlink(missing_ok=True)
    report = inventory(args.root.resolve(), evidence)
    target.write_text(serialize(report), encoding="utf-8")
    for scope in report["scopes"]:
        print(f"Composition {scope['lockfile']}: {scope['locked_packages']} locked, "
              f"{scope['resolved_packages']} resolved packages")
    print("Dependency composition: lock and metadata reconciliation SUCCESS")


if __name__ == "__main__":
    main()
