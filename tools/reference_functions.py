#!/usr/bin/env python3
"""C compiler AST census; source evidence, never runtime acceptance."""
import argparse
from collections import Counter
import csv
import json
from pathlib import Path
import subprocess

from check_profile_validation import ROOT, REFERENCE
from check_reference_surface import source_tree
from reference_test_manifest import read_tsv

FLAGS = ["-std=c11", "-D_GNU_SOURCE", "-x", "c", "-fsyntax-only",
         "-Xclang", "-ast-dump=json"]
STAGES = {
    "main": "M02/M05",
    "proxy": "M05/M06/M07/M08/M09",
    "transform": "M02/M04",
    "base64": "M03",
    "blake2s": "M03/M04",
    "chacha20": "M03",
    "cps": "M03/M04",
    "fastrand": "M03/M04",
    "log": "M02/M05",
}
HEADER = ["path", "name", "line", "linkage", "inline", "planned_stages"]


def local_definitions(ast, source_path, relative, contents):
    """Scan direct top-level definitions of the primary source/header only."""
    if ast.get("kind") != "TranslationUnitDecl":
        raise ValueError("Unexpected Clang AST root")
    records = []
    for node in ast.get("inner", []):
        if node.get("kind") != "FunctionDecl":
            continue
        if not any(child.get("kind") == "CompoundStmt" for child in node.get("inner", [])):
            continue
        loc = node.get("loc", {})
        # Clang uses compressed source locations. Primary-file locations may
        # omit file/line; includedFrom is present on included-file locations.
        if "expansionLoc" in loc:
            loc = loc["expansionLoc"]
        if "includedFrom" in loc:
            continue
        if "file" in loc and Path(loc["file"]).resolve() != source_path.resolve():
            continue
        name = node.get("name")
        offset = loc.get("offset")
        if not isinstance(name, str) or not name or not isinstance(offset, int):
            raise ValueError(f"{relative}: definition without source identifier")
        encoded = name.encode("ascii")
        if offset < 0 or contents[offset:offset + len(encoded)] != encoded:
            raise ValueError(f"{relative}: unsupported/macro-generated definition {name}")
        line = contents.count(b"\n", 0, offset) + 1
        records.append([
            relative, name, str(line),
            "internal" if node.get("storageClass") == "static" else "external",
            "yes" if node.get("inline") else "no",
            STAGES[source_path.stem],
        ])
    if len({(row[0], row[1]) for row in records}) != len(records):
        raise ValueError(f"{relative}: duplicate active definitions")
    return sorted(records, key=lambda row: (int(row[2]), row[1]))


def scan_file(reference, relative, compiler):
    path = (reference / relative).resolve()
    completed = subprocess.run(
        [compiler, *FLAGS, str(path)], cwd=reference, capture_output=True,
        check=True, timeout=60,
    )
    if len(completed.stdout) > 100 * 1024 * 1024:
        raise ValueError(f"{relative}: AST exceeds evidence size ceiling")
    ast = json.loads(completed.stdout)
    return local_definitions(ast, path, relative, path.read_bytes())


def production_paths(rows):
    paths = [row[0] for row in rows if row[4] == "c-runtime"]
    if len(paths) != len(set(paths)):
        raise ValueError("Duplicate production paths")
    if any(Path(path).suffix not in (".c", ".h") or Path(path).stem not in STAGES
           for path in paths):
        raise ValueError("Unregistered production source or header")
    if len(paths) != 17:
        raise ValueError("Unexpected pinned production file count")
    return paths


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--reference", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--compiler", default="clang")
    args = parser.parse_args()
    reference = args.reference.resolve()
    sha = subprocess.check_output(
        ["git", "-C", str(reference), "rev-parse", "HEAD"], text=True
    ).strip()
    if sha != REFERENCE:
        raise SystemExit(f"Wrong reference revision: {sha}")
    subprocess.run(["git", "-C", str(reference), "diff", "--exit-code", "HEAD", "--", "src"],
                   check=True, timeout=30)
    manifest = read_tsv(
        ROOT / "docs/reference-files.tsv", ["path", "mode", "blob_sha", "bytes", "category"]
    )
    if manifest != source_tree(reference):
        raise SystemExit("Pinned source manifest differs")
    paths = production_paths(manifest)
    records = []
    counts = {}
    for path in paths:
        found = scan_file(reference, path, args.compiler)
        counts[path] = len(found)
        records.extend(found)
        print(f"Reference functions {path}: {len(found)}")
    if any(counts[path] == 0 for path in paths if path.endswith(".c")):
        raise ValueError("Production C file has no discovered function definition")
    args.out.mkdir(parents=True, exist_ok=True)
    with (args.out / "functions.tsv").open("w", newline="", encoding="utf-8") as file:
        writer = csv.writer(file, delimiter="\t", lineterminator="\n")
        writer.writerow(HEADER)
        writer.writerows(records)
    report = {
        "reference": sha,
        "compiler": subprocess.check_output([args.compiler, "--version"], text=True).strip(),
        "target": subprocess.check_output([args.compiler, "-dumpmachine"], text=True).strip(),
        "flags": FLAGS,
        "scope": "active primary-file C definitions; inactive conditional code excluded",
        "files": counts,
        "definitions": len(records),
        "linkage": dict(Counter(row[3] for row in records)),
        "headers_scanned": sum(path.endswith(".h") for path in paths),
        "sources_scanned": sum(path.endswith(".c") for path in paths),
    }
    (args.out / "report.json").write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    print(f"Reference function census: {len(records)} active definitions in {len(paths)} files")


if __name__ == "__main__":
    main()
