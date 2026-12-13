#!/usr/bin/env python3
"""Regenerate the offline generator inventory from three pinned Git blobs."""
import argparse
from html.parser import HTMLParser
from pathlib import Path
import re
import subprocess
import sys

from check_profile_validation import ROOT, REFERENCE
from check_reference_cli import check_generator_boundary, option_rows

REGISTER = ROOT / "docs" / "generator-inventory.tsv"


def source(ref, path):
    return subprocess.check_output(
        ["git", "-C", str(ref), "show", f"{REFERENCE}:{path}"], text=True
    )


def quoted(text):
    return re.findall(r"'([^']+)'", text)


def declarations(js):
    check_generator_boundary(js)
    options = {row[0]: row for row in option_rows(js)}
    groups = {}
    for key in ("CONF", "HUB", "ROUTED"):
        groups[key] = quoted(re.search(rf"const {key} = \[(.*?)\];", js)[1])
    modes = groups["CONF"] + groups["HUB"]
    for number, line in enumerate(js.splitlines(), 1):
        field = re.match(r"    \{ name: '([\w-]+)'", line)
        if not field:
            continue
        limits = {}
        for key in ("modes", "scenarios", "nets"):
            restriction = re.search(rf"\b{key}: (\[[^]]+\]|[A-Z]+)", line)
            if restriction:
                value = restriction[1]
                limits[key] = quoted(value) if value.startswith("[") else groups[value]
        available = limits.get("modes", modes)
        kind = "option" if set(available).intersection(modes) else "hidden-option"
        _, arg, short, multiple, visibility, _ = options.pop(field[1])
        if (visibility == "hidden") != (kind == "hidden-option"):
            raise ValueError(f"Inconsistent availability at {number}")
        flags = [re.search(r"arg: '([^']+)'", line)[1] if arg == "value" else arg]
        if short != "-":
            flags.append("-" + short)
        if multiple == "yes":
            flags.append("multiple")
        for key in ("scenarios", "nets"):
            if key in limits:
                flags.append(key + "=" + ",".join(limits[key]))
        yield (number, kind, "--" + field[1], ",".join(available), " ".join(flags))
    if options:
        raise ValueError("Generator options missing from matrix")
    for match in re.finditer(r"\{ name: '([^']+)', id: '([^']+)'", js):
        yield (js.count("\n", 0, match.start()) + 1, "output", match[1], match[2], "-")


class Form(HTMLParser):
    """HTML comments are intentionally excluded. Retain markup defaults only."""
    def __init__(self):
        super().__init__()
        self.select = None
        self.rows = []

    def handle_starttag(self, tag, attributes):
        if tag not in {"input", "select", "textarea", "option"}:
            return
        attrs = dict(attributes)
        key = self.select if tag == "option" else attrs.get("id") or attrs.get("name")
        if not key:
            raise ValueError(f"Unnamed control at {self.getpos()}")
        if tag == "select":
            self.select = key
        kind = attrs.get("type", "text") if tag == "input" else tag
        flags = [flag for flag in ("checked", "selected", "readonly", "disabled") if flag in attrs]
        if "name" in attrs and attrs["name"] != key:
            flags.append("name=" + attrs["name"])
        self.rows.append((self.getpos()[0], "form-" + kind, key,
                          attrs.get("value", "-") or "(empty)", ",".join(flags) or "-"))

    def handle_endtag(self, tag):
        if tag == "select":
            self.select = None


def fields(html):
    page = Form()
    page.feed(html)
    page.close()
    yield from page.rows
    for name in ("IFACE_REQUIRED", "IFACE_OPTIONAL", "PEER_REQUIRED",
                 "PEER_OPTIONAL", "AWG_DEFAULT_KEYS"):
        match = re.search(rf"var {name} = \[(.*?)\];", html, re.S)
        if match:
            for field in quoted(match[1]):
                line = html.count("\n", 0, match.start(1) + match[1].index("'" + field + "'")) + 1
                yield (line, "config", field, name, "-")
    for group in ("SERVICES", "EXCLUSIONS"):
        block = re.search(rf"var {group} = \{{(.*?)\n    \}};", html, re.S)
        for item in re.finditer(r"^        (\w+):\s*\{list:\s*'([^']+)'", block[1], re.M):
            line = html.count("\n", 0, block.start(1) + item.start()) + 1
            yield (line, "choice", item[1], group, item[2])
    for number, line in enumerate(html.splitlines(), 1):
        if "AllowedPorts" in line and ".exec(line)" in line:
            yield (number, "config", "AllowedPorts", "comment", "extension")
        mapping = re.match(r"\s*\['(\w+)',\s*'(AWG_\w+)'\]", line)
        if mapping:
            yield (number, "mapping", mapping[1], mapping[2], "V3_ENV_MAP")


def inventory(ref):
    rows = ["source\tline\tkind\tparameter\tscope_or_value\tattributes"]
    for path in ("tools/awg-gen.js", "docs/conf3.0.html", "docs/configurator.html"):
        content = source(ref, path)
        records = declarations(content) if path.endswith(".js") else fields(content)
        for row in sorted(records):
            rows.append("\t".join([path, *map(str, row)]))
    return "\n".join(rows) + "\n"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--reference", type=Path, required=True)
    parser.add_argument("--print", action="store_true", dest="emit")
    args = parser.parse_args()
    head = subprocess.check_output(
        ["git", "-C", str(args.reference), "rev-parse", "HEAD"], text=True
    ).strip()
    if head != REFERENCE:
        raise SystemExit("Incorrect reference revision")
    actual = inventory(args.reference)
    if args.emit:
        sys.stdout.write(actual)
    elif actual != REGISTER.read_text(encoding="utf-8"):
        raise SystemExit("Generator register differs from the frozen source")
    else:
        print(f"Verified {len(actual.splitlines()) - 1} generator entries")


if __name__ == "__main__":
    main()
