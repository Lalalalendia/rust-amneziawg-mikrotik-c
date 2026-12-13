#!/usr/bin/env python3
"""Zero-debt policy, adapted from the owner's FUUL AST audit.
Static file-module graph, not a compiler call graph or macro expansion.
"""
from __future__ import annotations

import argparse
from collections import Counter, defaultdict
import json
from pathlib import Path
import subprocess
import tomllib

ROOT = Path(__file__).resolve().parents[2]
POLICY = ROOT / "architecture/rust-policy.toml"


def run(*args, **kwargs):
    return subprocess.run(args, check=True, **kwargs)


def crate_inventory(root, policy):
    data = tomllib.loads((root / "Cargo.toml").read_text(encoding="utf-8"))
    if "workspace" in data or data["package"]["name"] != "awg-proxy-rust":
        raise RuntimeError("New workspace/package requires reviewed inventory support")
    if data.get("lib", {}).get("path", "src/lib.rs") != "src/lib.rs":
        raise RuntimeError("Nonstandard library target requires reviewed inventory support")
    if any(b.get("path") != "src/main.rs" for b in data.get("bin", [])):
        raise RuntimeError("Nonstandard binary target requires reviewed inventory support")
    # Explicit nonstandard targets can compile files outside the audited
    # inventory. Require a reviewed inventory change before allowing them.
    if any(data.get(kind) for kind in ("test", "bench", "example")):
        raise RuntimeError("Explicit test/bench/example targets require reviewed inventory support")
    if data["package"].get("build") not in (None, False, "build.rs"):
        raise RuntimeError("Nonstandard build script requires reviewed inventory support")
    deps = {}
    local = set()
    for section in [data, *data.get("target", {}).values()]:
        for kind in ("dependencies", "dev-dependencies", "build-dependencies"):
            for alias, spec in section.get(kind, {}).items():
                spec = spec if isinstance(spec, dict) else {}
                dep = spec.get("package", alias)
                deps[(dep, kind)] = alias.replace("-", "_")
                if "path" in spec:
                    local.add(dep)
    return {"awg-proxy-rust": {"folder": root, "dependencies": deps,
                               "local_dependencies": sorted(local)}}


def inventory(root, crates):
    modules = {}
    for name, info in crates.items():
        folder = info["folder"]
        paths = []
        for directory in ("src", "tests", "benches", "examples"):
            source_root = folder / directory
            if source_root.is_symlink():
                raise RuntimeError(f"symlinked Rust source root: {source_root}")
            for entry in source_root.rglob("*"):
                if entry.is_symlink():
                    raise RuntimeError(f"symlinked source inventory entry: {entry}")
                if entry.is_file() and entry.suffix == ".rs":
                    paths.append(entry)
        if (folder / "build.rs").is_symlink():
            raise RuntimeError("symlinked build script")
        if (folder / "build.rs").is_file():
            paths.append(folder / "build.rs")
        for p in paths:
            if p.is_symlink():
                raise RuntimeError(f"symlinked Rust source: {p}")
            rel = p.relative_to(folder)
            parts = rel.with_suffix("").parts
            test = parts[0] in ("tests", "benches", "examples")
            if parts[0] == "src":
                parts = parts[1:]
                if parts == ("lib",):
                    module = ()
                elif parts == ("main",):
                    module = ("@main",)
                elif parts[0] == "bin":
                    module = ("@bin", *parts[1:])
                else:
                    module = parts[:-1] if parts[-1:] == ("mod",) else parts
            else:
                module = ("@" + parts[0], *parts[1:])
            if (name, module) in modules:
                raise RuntimeError(f"duplicate module identity: {rel}")
            modules[(name, module)] = {"path": p, "key": rel.as_posix(), "test": test}
    return modules


def resolve(path, scope, crate, module, modules, aliases):
    """Resolve longest file module prefix; no type/trait inference."""
    if not path:
        return None
    root = module + tuple(scope)
    head, tail = path[0], tuple(path[1:])
    candidates = []
    if head == "crate":
        # Binary crate:: is the binary root, not the package's lib.
        target = module[:2] if module[:1] == ("@bin",) else module[:1] if module and module[0].startswith("@") else ()
        candidates = [(crate, target + tail)]
    elif head == "self":
        candidates = [(crate, root + tail)]
    elif head == "super":
        target = root[:-1]
        while tail[:1] == ("super",):
            target, tail = target[:-1], tail[1:]
        candidates = [(crate, target + tail)]
    elif head in aliases:
        candidates = [(aliases[head], tail)]
    else:
        # Unqualified sibling/child modules and local module paths.
        candidates = [(crate, root + tuple(path)), (crate, module[:-1] + tuple(path))]
    for target, parts in candidates:
        for i in range(len(parts), -1, -1):
            # Unqualified types must not resolve spuriously to crate root.
            if i == 0 and head not in ("crate", "self", "super") and head not in aliases:
                continue
            if i <= len(root) and target == crate and head not in ("crate", "self", "super") and parts[:i] == root[:i]:
                continue
            if (target, parts[:i]) in modules:
                return target, parts[:i]
    return None


def cyclic_edges(graph):
    """Each edge that participates in a cycle; additions cannot hide in an SCC."""
    def reaches(start, goal):
        pending, seen = [start], set()
        while pending:
            node = pending.pop()
            if node == goal:
                return True
            if node not in seen:
                seen.add(node)
                pending.extend(graph.get(node, ()))
        return False

    return {(a, b) for a, targets in graph.items() for b in targets if reaches(b, a)}


def owner(crate, module, policy):
    if not module:
        return "facade"
    if module[0] in ("@main", "@bin", "@build"):
        return "entry"
    return policy["source_owners"].get(module[0], "UNREGISTERED")


def measure(root, binary, policy):
    crates = crate_inventory(root, policy)
    modules = inventory(root, crates)
    ordered = sorted(modules.items(), key=lambda item: item[1]["key"])
    payload = "".join(json.dumps(info["path"].read_text(encoding="utf-8")) + "\n" for _, info in ordered)
    proc = run(str(binary), input=payload, encoding="utf-8", stdout=subprocess.PIPE)
    parsed = [json.loads(line) for line in proc.stdout.splitlines()]
    if len(parsed) != len(ordered):
        raise RuntimeError("AST scanner lost files")
    limits = policy["limits"]
    violations, warnings = {}, {}
    files, graph = {}, defaultdict(set)

    def limit(kind, key, value, warning, hard=None):
        if value > warning:
            warnings[f"{kind}:{key}"] = value
        if hard is not None and value > hard:
            violations[f"{kind}:{key}"] = value

    for name, info in crates.items():
        for dep in info["local_dependencies"]:
            violations[f"unregistered-local-dependency:{name}->{dep}"] = 1
        deps = info["dependencies"]
        external = {dep for dep, _ in deps if dep not in crates}
        limit("external-dependencies", name, len(external), limits["external_dependencies_warn"], limits["external_dependencies_max"])

    if not ordered or not any(not info['test'] for _, info in ordered):
        raise RuntimeError('No production Rust files found')
    for ((crate, module), info), result in zip(ordered, parsed):
        key = info["key"]
        if not result["ok"]:
            raise RuntimeError(f"cannot parse {key}: {result['error']}")
        facts = result["facts"]
        count = len(info["path"].read_text(encoding="utf-8").splitlines())
        test = info["test"]
        size = "test" if test else "production"
        limit("file-lines", key, count, limits[f"{size}_warn"], limits[f"{size}_max"])
        files[key] = {"lines": count, "kind": size, "public_api": facts["public_api"]}
        # Production file identity must match the source inventory. The
        # separate visitor includes inline test-only and conditional items.
        if not test:
            for finding in facts["source_boundaries"]:
                kind, line = finding["kind"], finding["line"]
                token = f"source-boundary:{key}:{line}:{kind}"
                violations[token] = violations.get(token, 0) + 1
        if test:
            continue
        this_owner = owner(crate, module, policy)
        if this_owner == "UNREGISTERED":
            violations[f"unregistered-module:{key}"] = 1
        aliases = {name.replace("-", "_"): name for name in crates}
        aliases.update({alias: dep for (dep, _), alias in crates[crate]["dependencies"].items() if dep in crates})
        for item in facts["paths"]:
            other = resolve(item["path"], item["scope"], crate, module, modules, aliases)
            if other is None or other == (crate, module):
                continue
            target = modules[other]["key"]
            if modules[other]["test"]:
                violations[f'production-to-test:{key}->{target}'] = 1
                continue
            graph[key].add(target)
            other_owner = owner(*other, policy)
            if crate == other[0] and this_owner and other_owner and other_owner not in policy["allowed_source_owners"].get(this_owner, []):
                violations[f"module-boundary:{key}->{target}"] = 1
        for glob in facts["wildcards"]:
            label = "::".join(glob["scope"] + glob["path"])
            token = f"wildcard:{key}:{label}"
            violations[token] = violations.get(token, 0) + 1
        limit("public-api", key, facts["public_api"], limits["public_api_warn"])
        names = Counter()
        for f in facts["functions"]:
            name = f["name"]
            names[name] += 1
            label = f"{key}:{name}#{names[name]}"
            limit("function-lines", label, f["lines"], limits["function_warn"], limits["function_max"])
            limit("complexity", label, f["complexity"], limits["complexity_warn"], limits["complexity_max"])

    incoming = Counter(target for targets in graph.values() for target in targets)
    for key, info in files.items():
        if info["kind"] == "test":
            continue
        out, inc = len(graph[key]), incoming[key]
        info.update(fanout=out, fanin=inc, dependencies=sorted(graph[key]))
        limit("fanout", key, out, limits["fanout_warn"], limits["fanout_max"])
        limit("fanin", key, inc, limits["fanin_warn"])
    for a, b in cyclic_edges(graph):
        violations[f"cycle:{a}->{b}"] = 1
    return {"files": files, "warnings": warnings, "violations": violations}


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--scanner", required=True, type=Path)
    parser.add_argument("--out", required=True, type=Path)
    args = parser.parse_args()
    policy = tomllib.loads(POLICY.read_text(encoding="utf-8"))
    report = measure(ROOT, args.scanner.resolve(), policy)
    # The scanner is a separate developer package; measure its file sizes too.
    for p in sorted((ROOT / "tools/repository-audit/src").rglob("*.rs")):
        key = p.relative_to(ROOT).as_posix()
        lines = len(p.read_text(encoding="utf-8").splitlines())
        report["files"][key] = {"lines": lines, "kind": "tool"}
        if lines > policy["limits"]["test_warn"]:
            report["warnings"][f"file-lines:{key}"] = lines
        if lines > policy["limits"]["test_max"]:
            report["violations"][f"file-lines:{key}"] = lines
    args.out.parent.mkdir(parents=True, exist_ok=True)
    args.out.write_text(json.dumps(report, indent=2, sort_keys=True) + "\n", encoding="utf-8")
    print(json.dumps(report, indent=2, sort_keys=True))
    return int(bool(report["violations"]))


if __name__ == "__main__":
    raise SystemExit(main())
