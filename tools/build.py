#!/usr/bin/env python3
"""The radio's firmware, one command: the tests, the build, the file to install (the slot image, then its name fonts).

  python tools/build.py                # dist/rt880-ui-v<version>-receive-only-slot.bin: it can't transmit
  python tools/build.py --transmit     # ...-transmit-slot.bin: it can. NOT VALIDATED: read docs/VALIDATION.md first
  python tools/build.py --diag         # with the cable's whole DEBUG message, for development (with --transmit or without)
  python tools/build.py --bench        # the RF bench's image: dry transmissions only, keyed over the cable too
  ... --name TEXT                      # TEXT in the file's name too
  ... --quick                          # without the tests

The version is `build!()` in app/src/lib.rs, nowhere else. An image that is already there is never overwritten: a new
build needs a new version or name. Stops at the first thing that fails. The same source gives the same file, byte for byte,
whatever folder it is in (docs/BUILDING.md).
"""
import argparse
import os
import pathlib
import re
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
ELF = ROOT / "target/thumbv7em-none-eabihf/release/rt880-radio"
TARGET = ROOT / "radio/thumbv7em-none-eabihf.json"  # the compiler's own, without the frame pointer (.cargo/config.toml)
RAW = ROOT / "target/radio/rt880-radio.bin"
NAMES = ROOT / "target/radio/names.bin"
sys.path.insert(0, str(ROOT / "tools"))


def run(*cmd, cwd=ROOT):
    print("$", " ".join(str(c) for c in cmd), flush=True)
    if subprocess.run([str(c) for c in cmd], cwd=cwd).returncode:
        sys.exit("stopped: that failed")


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    for flag in ("transmit", "diag", "bench", "quick"):
        p.add_argument("--" + flag, action="store_true")
    p.add_argument("--name", default="")
    o = p.parse_args()
    if o.bench and (o.transmit or o.diag):
        p.error("--bench is an image of its own")
    kind = "bench" if o.bench else ("transmit" if o.transmit else "receive-only") + ("-diag" if o.diag else "")
    features = ["tx-bench"] if o.bench else [f for f in ("transmit", "diag") if getattr(o, f)]
    sys.dont_write_bytecode = True
    os.environ["PYTHONDONTWRITEBYTECODE"] = "1"
    os.environ["PATH"] += os.pathsep + str(pathlib.Path.home() / ".cargo" / "bin")
    from size_report import llvm
    lib = (ROOT / "app/src/lib.rs").read_text(encoding="utf-8")
    ver = re.search(r'macro_rules! build \{\s*\(\) => \{\s*"([0-9.]+)"', lib).group(1)
    out = ROOT / "dist" / f"rt880-ui-v{ver}-{kind}{'-' + o.name if o.name else ''}-slot.bin"
    if out.exists():
        sys.exit(f"{out} is already there: a new version (build! in app/src/lib.rs) or another --name")
    if not o.quick:
        run(sys.executable, "tools/test_flash.py")
        run("cargo", "test", "-q", cwd=ROOT / "linktest")
        run("cargo", "test", "-q", "--no-default-features", "--test", "rxonly", cwd=ROOT / "linktest")
        if o.bench:
            run("cargo", "test", "-q", "--features", "tx-bench", "--test", "bench", cwd=ROOT / "linktest")
    run("cargo", "build", "--release", "-p", "rt880-radio", "--target", TARGET, "-Zjson-target-spec",
        "-Zbuild-std=core", "-Zbuild-std-features=optimize_for_size", *(["--features", ",".join(features)] if features else []))
    RAW.parent.mkdir(parents=True, exist_ok=True)
    out.parent.mkdir(exist_ok=True)
    run(llvm("llvm-objcopy"), "-O", "binary", ELF, RAW)
    # the name fonts from the same Ferrite the image was built with; rt880_slot.py checks that they match
    run("cargo", "run", "-q", "--release", "-p", "rt880-sim", "--", "fonts", NAMES)
    run(sys.executable, "tools/rt880_slot.py", RAW, out, NAMES)


if __name__ == "__main__":
    main()
