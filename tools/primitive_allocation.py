"""External whole-process allocation deltas for synthetic primitive probes."""
import json
import os
from pathlib import Path
import re
import subprocess

SHORT = "0001"
LONG = "1000"
COUNTS = re.compile(
    r"total heap usage: ([0-9,]+) allocs, ([0-9,]+) frees, ([0-9,]+) bytes allocated"
)


def require_positive_controls(out):
    version = subprocess.check_output(["valgrind", "--version"], text=True).strip()
    control = json.loads((out / "allocation-report.json").read_text(encoding="utf-8"))
    positive = [row for row in control["results"] if row["control"]]
    if (control["tool"] != version or len(positive) != 2 or control["failures"]
            or not all(row["passed"] for row in positive)):
        raise SystemExit("Require successful same-version primitive allocation controls")
    return version


def observe(executable, language, case, count, logs):
    operation, size = case
    log = logs / f"{language}-{operation}-{size}-{count}.txt"
    completed = subprocess.run(
        ["valgrind", "--tool=memcheck", "--leak-check=full",
         "--errors-for-leak-kinds=definite,indirect", "--error-exitcode=99",
         f"--log-file={log}", str(executable), "--alloc", operation, str(size), count],
        check=True, capture_output=True, text=True, timeout=90,
        env={**os.environ, "LC_ALL": "C"},
    )
    fields = completed.stdout.strip().split("\t")
    if len(fields) != 5 or fields[:3] != [operation, str(size), str(int(count))]:
        raise ValueError(f"Unexpected probe output: {language} {case} {count}")
    if int(fields[3]) <= 0 or int(fields[4]) < 0:
        raise ValueError("Invalid probe result")
    matches = COUNTS.findall(log.read_text(encoding="utf-8"))
    if len(matches) != 1:
        raise ValueError(f"Expected exactly one Valgrind heap summary: {log.name}")
    allocations, frees, allocated_bytes = (int(value.replace(",", "")) for value in matches[0])
    return dict(allocations=allocations, frees=frees, bytes=allocated_bytes,
                checksum=int(fields[4]))


def measure_allocations(executables, cases, out):
    logs = (out / "allocations").resolve()
    logs.mkdir(parents=True, exist_ok=True)
    results = []
    failures = []
    for case in [*cases, ("control", 64)]:
        observed = {}
        for language, executable in executables.items():
            short = observe(executable, language, case, SHORT, logs)
            long = observe(executable, language, case, LONG, logs)
            observed[language] = (short, long)
            delta = {key: long[key] - short[key] for key in ("allocations", "frees", "bytes")}
            control = case[0] == "control"
            if control:
                passed = delta["allocations"] >= 999 and delta["bytes"] >= 999 * 256
            else:
                passed = delta == {"allocations": 0, "frees": 0, "bytes": 0}
            results.append(dict(language=language, operation=case[0], size=case[1],
                                short=short, long=long, delta=delta,
                                control=control, passed=passed))
            if not passed:
                failures.append(f"{language} {case}: {delta}")
        for index in (0, 1):
            if observed["c"][index]["checksum"] != observed["rust"][index]["checksum"]:
                failures.append(f"checksum differs: {case}, run {index}")
    version = subprocess.check_output(["valgrind", "--version"], text=True).strip()
    report = dict(tool=version, short_iterations=1, long_iterations=1000,
                  scope="whole-process intercepted heap allocation deltas",
                  results=results, failures=failures)
    (out / "allocation-report.json").write_text(
        json.dumps(report, indent=2) + "\n", encoding="utf-8")
    for result in results:
        delta = result["delta"]
        print(f"allocation {result['language']} {result['operation']} {result['size']}B: "
              f"delta {delta['allocations']} allocations, {delta['bytes']} bytes; "
              f"{'PASS' if result['passed'] else 'FAIL'}")
    if failures:
        raise SystemExit("\n".join(failures))
    print("Allocation observer: 18 zero-growth comparisons and 2 positive controls passed")
