"""Cross-feed synthetic frames between the pinned C helper and Rust."""
import argparse
from pathlib import Path
import subprocess
import tempfile

from check_profile_validation import ROOT, REFERENCE


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--reference", type=Path, required=True)
    source = parser.parse_args().reference.resolve()
    sha = subprocess.check_output(
        ["git", "-C", source, "rev-parse", "HEAD"], text=True
    ).strip()
    if sha != REFERENCE:
        raise SystemExit(f"Wrong reference revision: {sha}")
    names = ("blake2s", "chacha20", "cps", "transform", "fastrand", "base64", "log")
    with tempfile.TemporaryDirectory() as temporary:
        exe = Path(temporary) / "wire"
        subprocess.run(
            ["cc", "-std=c11", "-Wall", "-Wextra", "-Werror", "-D_GNU_SOURCE",
             "-pthread", "-I", source / "src", ROOT / "tests/reference/wire_parity.c",
             *(source / "src" / f"{name}.c" for name in names), "-o", exe],
            check=True, timeout=60,
        )
        corpus = subprocess.check_output([exe, "generate"], timeout=10)
        rust = subprocess.check_output(
            ["cargo", "run", "--quiet", "--locked", "--example", "wire_parity"],
            cwd=ROOT, input=corpus, timeout=180,
        )
        subprocess.run([exe, "verify"], check=True, input=rust, timeout=10)
    print(f"C reference {sha}: 112 C to Rust and 112 Rust to C frames passed")


if __name__ == "__main__":
    main()
