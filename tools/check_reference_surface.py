#!/usr/bin/env python3
"""Verify the frozen file census and external test harness registry."""
import argparse
from collections import Counter
from pathlib import Path
import re
import subprocess

from check_profile_validation import ROOT, REFERENCE
from reference_test_manifest import read_tsv


def category(path):
    if path.startswith("src/test"):
        return "c-test"
    if path.startswith("src/"):
        return "c-runtime"
    if path.startswith("tests/"):
        return "external-test"
    if path.startswith("bench/"):
        return "benchmark"
    if path.startswith("tools/"):
        return "generator"
    if path.startswith("docs/") and path.endswith(".html"):
        return "web"
    if path.startswith("docs/") or path in ("README.md", "README_en.md", "CHANGELOG.md", "AGENTS.md"):
        return "documentation"
    if (path.startswith(".github/workflows/") or path in ("Makefile", "Dockerfile", "build-c.sh")
            or path.startswith("scripts/")):
        return "build-operation"
    return "repository"


def source_tree(reference):
    data = subprocess.check_output(
        ["git", "-C", str(reference), "ls-tree", "-r", "-l", "-z", "--full-tree", REFERENCE]
    )
    rows = []
    for record in data.split(b"\0"):
        if not record:
            continue
        metadata, raw_path = record.split(b"\t", 1)
        mode, kind, oid, size = metadata.decode("ascii").split()
        if kind != "blob":
            raise ValueError(f"Unexpected reference tree entry: {kind}")
        path = raw_path.decode("utf-8")
        rows.append([path, mode, oid, str(int(size)), category(path)])
    return sorted(rows, key=lambda row: row[0])


def verify_harnesses(rows, expected_paths, reference):
    if [row[0] for row in rows] != expected_paths:
        raise ValueError("External test registry differs from reference file inventory")
    counts = Counter()
    for path, scope, stage, harness, prerequisites, acceptance, status in rows:
        if not all((scope, stage, prerequisites, acceptance)) or status != "not-executed":
            raise ValueError(f"Missing harness contract or unsupported acceptance status: {path}")
        if not re.fullmatch(r"M\d\d(?:/M\d\d)*", stage):
            raise ValueError(f"Invalid roadmap stage: {stage}")
        source = (reference / path).read_text(encoding="utf-8")
        if path.endswith(".test.js"):
            if harness != "offline-js" or "jsdom" not in prerequisites:
                raise ValueError(f"Incorrect JavaScript harness requirements: {path}")
            if not re.search(r"require\(['\"]jsdom['\"]\)", source):
                raise ValueError(f"Reference jsdom import not found: {path}")
            if "process.exit(" not in source:
                raise ValueError(f"Missing explicit process exit contract: {path}")
        elif path.endswith(".test.sh"):
            if harness != "isolated-docker" or "Docker" not in prerequisites:
                raise ValueError(f"Shell isolation prerequisite missing: {path}")
            if not source.startswith("#!/bin/bash") or not re.search(r"\bdocker\b", source):
                raise ValueError(f"Reference Docker/Bash harness differs: {path}")
        else:
            raise ValueError(f"Unknown external test harness: {path}")
        counts[harness] += 1
    return counts


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--reference", type=Path, required=True)
    reference = parser.parse_args().reference.resolve()
    sha = subprocess.check_output(
        ["git", "-C", str(reference), "rev-parse", "HEAD"], text=True
    ).strip()
    if sha != REFERENCE:
        raise SystemExit(f"Wrong reference revision: {sha}")
    rows = read_tsv(
        ROOT / "docs/reference-files.tsv", ["path", "mode", "blob_sha", "bytes", "category"]
    )
    if rows != source_tree(reference):
        raise SystemExit("File manifest differs from pinned Git tree")
    expected = [row[0] for row in rows if row[4] == "external-test"]
    harnesses = read_tsv(
        ROOT / "docs/reference-external-tests.tsv",
        ["path", "scope", "planned_stage", "harness", "prerequisites", "acceptance", "status"],
    )
    counts = verify_harnesses(harnesses, expected, reference)
    print(f"Reference surface: {len(rows)} files, {sum(int(row[3]) for row in rows)} bytes")
    print(f"External harnesses: {counts['offline-js']} JavaScript, "
          f"{counts['isolated-docker']} isolated Docker; inventory only")


if __name__ == "__main__":
    main()
