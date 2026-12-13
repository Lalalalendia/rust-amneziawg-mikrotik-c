#!/usr/bin/env python3
"""Source-level inventory of the pinned CLI declarations and startup exits."""
import argparse
from pathlib import Path
import re
import subprocess

from check_profile_validation import ROOT, REFERENCE
from reference_test_manifest import read_tsv

OPTION_HEADER = ["option", "kind", "short_alias", "repeatable", "visibility", "status"]
EXIT_HEADER = ["line", "kind", "exit_code"]


def option_rows(source):
    table = re.search(r"^const OPTIONS = \[\n(.*?)^\];$", source, re.MULTILINE | re.DOTALL)
    if not table:
        raise ValueError("Generator option declaration table missing")
    rows = []
    for name, metadata in re.findall(
        r"^\s*\{\s*name:\s*'([a-z0-9-]+)'([^\n]*)", table.group(1), re.MULTILINE
    ):
        flag = bool(re.search(r"\bbool:\s*true\b", metadata))
        value = bool(re.search(r"\barg:\s*'[^']+'", metadata))
        if flag == value:
            raise ValueError(f"{name}: ambiguous argument kind")
        alias = re.search(r"\bshort:\s*'([a-z])'", metadata)
        repeated = bool(re.search(r"\bmultiple:\s*true\b", metadata))
        hidden = bool(re.search(r"\bmodes:\s*\[\s*'site-to-site'\s*\]", metadata))
        rows.append([name, "boolean" if flag else "value", alias[1] if alias else "-",
                     "yes" if repeated else "no", "hidden" if hidden else "offered",
                     "reference-only"])
    if not rows or len({row[0] for row in rows}) != len(rows):
        raise ValueError("Missing or duplicate option declaration")
    aliases = [row[2] for row in rows if row[2] != "-"]
    if len(aliases) != len(set(aliases)):
        raise ValueError("Duplicate short alias")
    return rows


def check_generator_boundary(source):
    # The source-level inventory is deliberately tied to the pinned table
    # shape and current visibility predicate, not a general JavaScript parser.
    markers = [
        "const CONF = ['container', 'standalone', 'warp'];",
        "const HUB = ['server'];",
        "const MODES = CONF.concat(HUB);",
        "const offered = o => !o.modes || o.modes.some(m => MODES.indexOf(m) >= 0);",
        "if (!o.name || !offered(o)) return;",
        "allowPositionals: true, strict: true",
        "if (o.multiple) spec[o.name].multiple = true;",
        "process.exitCode = run(process.argv.slice(2),",
    ]
    if any(marker not in source for marker in markers):
        raise ValueError("Pinned CLI parser contract changed; review manifest")


def exit_rows(source):
    if not re.search(r"static void fatal\(const char \*msg\)\s*\{[^}]*_exit\(1\);",
                     source, re.DOTALL):
        raise ValueError("Startup fatal helper contract differs")
    rows = []
    for line_number, line in enumerate(source.splitlines(), start=1):
        if re.match(r"^\s*static void fatal\(", line):
            continue
        direct = re.search(r"\b_exit\((\d+)\)", line)
        if direct:
            if direct[1] != "1":
                raise ValueError("Unexpected direct startup termination code")
            rows.append([str(line_number), "direct-exit", direct[1]])
        elif re.search(r"\bfatal\(", line):
            rows.append([str(line_number), "fatal-helper", "1"])
    if not rows:
        raise ValueError("No startup termination sites found")
    return rows


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--reference", type=Path, required=True)
    reference = parser.parse_args().reference.resolve()
    sha = subprocess.check_output(
        ["git", "-C", str(reference), "rev-parse", "HEAD"], text=True
    ).strip()
    if sha != REFERENCE:
        raise SystemExit(f"Wrong reference revision: {sha}")
    source = (reference / "tools/awg-gen.js").read_text(encoding="utf-8")
    main_source = (reference / "src/main.c").read_text(encoding="utf-8")
    check_generator_boundary(source)
    options = option_rows(source)
    if options != read_tsv(ROOT / "docs/reference-cli-options.tsv", OPTION_HEADER):
        raise SystemExit("Generator declaration inventory differs")
    exits = exit_rows(main_source)
    if exits != read_tsv(ROOT / "docs/reference-startup-exits.tsv", EXIT_HEADER):
        raise SystemExit("Startup termination inventory differs")
    hidden = sum(row[4] == "hidden" for row in options)
    flags = sum(row[1] == "boolean" for row in options)
    print(f"Reference CLI: {len(options)} declarations, {len(options) - hidden} offered, "
          f"{hidden} hidden; {flags} boolean, {len(options) - flags} value options")
    print(f"Reference startup: {len(exits)} explicit termination sites; all exit status 1")
    print("Source inventory only; generator/runtime not executed")


if __name__ == "__main__":
    main()
