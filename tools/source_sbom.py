#!/usr/bin/env python3
"""Convert reconciled Cargo composition evidence into scoped CycloneDX BOMs."""
import argparse
import json
from pathlib import Path
import re
from urllib.parse import quote

from dependency_composition import REGISTRY, package_id, require, serialize

SCOPES = {
    "Cargo.lock": "product.cdx.json",
    "tools/repository-audit/Cargo.lock": "repository-audit.cdx.json",
}


def property_value(name, value):
    return {"name": "awg:" + name, "value": str(value)}


def component(item, root=False):
    key = item["name"], item["version"], item["source"]
    require(item["id"] == package_id(key), "Inconsistent component identity")
    require(key[2] is None if root else key[2] == REGISTRY,
            "Unexpected component source")
    result = {
        "type": "application" if root else "library",
        "bom-ref": item["id"],
        "name": item["name"],
        "version": item["version"],
        "properties": [
            property_value("cargo-metadata-resolved",
                           str(item["resolved_dependencies"] is not None).lower()),
        ],
    }
    checksum = item["checksum_sha256"]
    if root:
        require(checksum is None, "Unexpected local checksum")
    else:
        require(isinstance(checksum, str) and re.fullmatch(r"[a-f0-9]{64}", checksum),
                "Invalid registry archive checksum")
        result["purl"] = "pkg:cargo/" + quote(key[0], safe="") + "@" + quote(key[1], safe="")
        result["hashes"] = [{"alg": "SHA-256", "content": checksum}]
        result["properties"].append(property_value("hash-subject", "registry-archive"))
    return result


def make_bom(revision, scope):
    require(bool(re.fullmatch(r"[a-f0-9]{40}", revision)), "Invalid revision")
    for field in ("lock_sha256", "manifest_sha256"):
        require(bool(re.fullmatch(r"[a-f0-9]{64}", scope[field])), "Invalid input digest")
    entries = scope["components"]
    ids = {item["id"] for item in entries}
    require(len(ids) == len(entries) == scope["locked_packages"], "Invalid component count")
    require(scope["root"] in ids, "Missing root component")
    require(sum(item["resolved_dependencies"] is not None for item in entries)
            == scope["resolved_packages"], "Invalid resolved package count")
    root = None
    components = []
    dependencies = []
    for item in sorted(entries, key=lambda value: value["id"]):
        is_root = item["id"] == scope["root"]
        value = component(item, is_root)
        if is_root:
            root = value
            require(item["resolved_dependencies"] is not None, "Unresolved root")
        else:
            components.append(value)
        edges = item["locked_dependencies"]
        require(len(set(edges)) == len(edges) and set(edges) <= ids,
                "Invalid locked dependency edge")
        resolved = item["resolved_dependencies"]
        if resolved is not None:
            require(len(set(resolved)) == len(resolved) and set(resolved) <= set(edges),
                    "Invalid resolved dependency edge")
        dependencies.append({"ref": item["id"], "dependsOn": sorted(edges)})
    return {
        "$schema": "http://cyclonedx.org/schema/bom-1.6.schema.json",
        "bomFormat": "CycloneDX",
        "specVersion": "1.6",
        "version": 1,
        "metadata": {
            "component": root,
            "properties": [
                property_value("inventory-kind", "cargo-lock-source"),
                property_value("revision", revision),
                property_value("lockfile", scope["lockfile"]),
                property_value("lock-sha256", scope["lock_sha256"]),
                property_value("manifest-sha256", scope["manifest_sha256"]),
                property_value("graph-kind", "locked-dependencies"),
                property_value("binary-membership", "not-established"),
            ],
        },
        "components": components,
        "dependencies": dependencies,
    }


def render(report):
    require(report["schema"] == "cargo-composition-v1", "Unsupported composition schema")
    scopes = report["scopes"]
    paths = [scope["lockfile"] for scope in scopes]
    require(len(paths) == len(set(paths)) and set(paths) == set(SCOPES),
            "Unexpected source BOM scopes")
    return {
        SCOPES[scope["lockfile"]]: serialize(make_bom(report["revision"], scope))
        for scope in scopes
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--evidence", required=True, type=Path)
    evidence = parser.parse_args().evidence
    for filename in SCOPES.values():
        (evidence / filename).unlink(missing_ok=True)
    report = json.loads((evidence / "composition.json").read_text(encoding="utf-8"))
    outputs = render(report)
    for filename, payload in sorted(outputs.items()):
        (evidence / filename).write_text(payload, encoding="utf-8")
        print("Source BOM:", filename)


if __name__ == "__main__":
    main()
