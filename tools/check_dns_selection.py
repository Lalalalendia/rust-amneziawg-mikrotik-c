"""Reproduce the ordered family selection corpus against the pinned C helper."""
import argparse
from pathlib import Path
import subprocess
import tempfile

from check_profile_validation import REFERENCE, ROOT


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--reference", type=Path, required=True)
    reference = parser.parse_args().reference.resolve()
    sha = subprocess.check_output(
        ["git", "-C", str(reference), "rev-parse", "HEAD"], text=True
    ).strip()
    if sha != REFERENCE:
        raise SystemExit(f"Wrong reference revision: {sha}")
    source = reference / "src"
    names = ("blake2s", "chacha20", "cps", "transform", "fastrand", "base64", "log")
    with tempfile.TemporaryDirectory() as temporary:
        exe = Path(temporary) / "dns-selection"
        subprocess.run(
            ["cc", "-std=c11", "-Wall", "-Wextra", "-Werror", "-D_GNU_SOURCE",
             "-pthread", "-I", source, ROOT / "tests/reference/dns_selection.c",
             *(source / f"{name}.c" for name in names), "-o", exe],
            check=True, timeout=60,
        )
        actual = subprocess.check_output([exe], timeout=10)
    expected = (ROOT / "tests/fixtures/dns_selection.tsv").read_bytes()
    if actual != expected or len(actual.splitlines()) != 113:
        raise SystemExit("Pinned C address selection fixture differs")
    print(f"C reference {sha}: 112 ordered DNS selections confirmed")


if __name__ == "__main__":
    main()
