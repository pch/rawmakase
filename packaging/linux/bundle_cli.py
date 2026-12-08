#!/usr/bin/env python3
"""Stage the standalone headless `rawmakase-cli` Linux payload: the binary,
the pinned ONNX Runtime library beside it (opened lazily for AI Denoise), and
their notices. Verifies architecture, minimal system-library linkage and
maximum glibc / libstdc++ symbol versions (`objdump -T`) on the binary and
every bundled shared library."""
import argparse
import os
from pathlib import Path
import platform
import re
import shutil
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "packaging"))

import check_programs
import onnxruntime

# Minimal Linux system libraries `rawmakase-cli` may link: no GUI/windowing,
# no Vulkan, no SQLite, no libstdc++ or zlib.
CLI_SYSTEM = check_programs.LINUX_SYSTEM
# ONNX Runtime additionally links libstdc++.so.6 (present in Amazon Linux 2023
# and other glibc 2.34+ server images).
RUNTIME_SYSTEM = re.compile(
    r"^(linux-(vdso|gate)[\w.]*|ld-linux[-\w.]*|"
    r"lib(c|m|dl|pthread|rt|util|gcc_s|stdc\+\+)\.so[.\d]*)$"
)
# Symbol version tokens in `objdump -T`, e.g. `(GLIBC_2.34) dlopen` or
# `GLIBCXX_3.4.22  _ZN...`.
SYMBOL_VERSION_RE = re.compile(
    r"\b(?:\()?((?:GLIBC|GLIBCXX|CXXABI|GCC)_([0-9]+(?:\.[0-9]+)+))(?:\))?\s+(\S+)\s*$"
)
DEFAULT_MAX_GLIBC = "2.34"
DEFAULT_MAX_GLIBCXX = "3.4.29"
DEFAULT_MAX_CXXABI = "1.3.13"


def parse_version(text):
    """Parse a dotted numeric version like `'2.34'` into a tuple of ints."""
    parts = text.split(".")
    if not parts or any(not part.isdigit() for part in parts):
        raise ValueError(f"invalid version string: {text!r}")
    return tuple(int(part) for part in parts)


def format_version(version):
    return ".".join(str(part) for part in version)


def symbol_versions(output):
    """Return `{prefix: [(version_tuple, symbol), ...]}` from `objdump -T` output."""
    found = {}
    for line in output.splitlines():
        match = SYMBOL_VERSION_RE.search(line)
        if not match:
            continue
        token, ver_text, symbol = match.groups()
        prefix = token.split("_", 1)[0]
        found.setdefault(prefix, []).append((parse_version(ver_text), symbol))
    return found


def check_symbol_versions(path, max_versions, output=None):
    """Fail if `path` references any symbol newer than `max_versions` (`{prefix: 'X.Y'}`)."""
    if output is None:
        result = subprocess.run(
            ["objdump", "-T", str(path)],
            capture_output=True,
            text=True,
        )
        if result.returncode != 0:
            raise SystemExit(
                f"objdump -T failed on {path}: {result.stderr.strip() or result.stdout.strip()}"
            )
        output = result.stdout
    found = symbol_versions(output)
    if "GLIBC" in max_versions and not found.get("GLIBC"):
        raise SystemExit(f"{path}: objdump -T reported no GLIBC symbol versions")
    violations = []
    summary = []
    for prefix, limit_text in max_versions.items():
        limit = parse_version(limit_text)
        entries = found.get(prefix, [])
        if not entries:
            continue
        highest = max(ver for ver, _ in entries)
        summary.append(f"{prefix}_{format_version(highest)}")
        offending = sorted({
            f"{prefix}_{format_version(ver)} ({sym})"
            for ver, sym in entries
            if ver > limit
        })
        if offending:
            shown = ", ".join(offending[:8])
            extra = f" (+{len(offending) - 8} more)" if len(offending) > 8 else ""
            violations.append(
                f"{prefix} > {limit_text}: {shown}{extra}"
            )
    if violations:
        raise SystemExit(f"{path} exceeds symbol version limits: {'; '.join(violations)}")
    return summary


def check_libraries(path, allowed, listing=None):
    """Fail if `ldd` reports missing libraries or any library outside `allowed`."""
    if listing is None:
        env = dict(os.environ)
        env.pop("LD_LIBRARY_PATH", None)
        result = subprocess.run(
            ["ldd", str(path)],
            capture_output=True,
            text=True,
            env=env,
        )
        if result.returncode != 0:
            raise SystemExit(
                f"ldd failed on {path}: {result.stderr.strip() or result.stdout.strip()}"
            )
        listing = result.stdout
    if "not found" in listing:
        raise SystemExit(f"{path} has unresolved shared libraries:\n{listing.strip()}")
    foreign = []
    for line in listing.splitlines():
        line = line.strip()
        if not line:
            continue
        name = Path(line.split()[0]).name
        if not allowed.match(name):
            foreign.append(name)
    if foreign:
        raise SystemExit(f"{path} links libraries outside the headless baseline: {foreign}")


def check_elf(path, expected_arch, allowed_libs, max_versions):
    """Run architecture, `ldd` and `objdump -T` checks on one ELF file."""
    data = path.read_bytes()
    found_arches = check_programs.architectures(data)
    if found_arches != [expected_arch]:
        raise SystemExit(f"{path} is built for {found_arches}, expected [{expected_arch}]")
    check_libraries(path, allowed_libs)
    versions = check_symbol_versions(path, max_versions)
    print(f"{path.name}: {expected_arch}, {', '.join(versions)}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path, help="path to built rawmakase-cli executable")
    parser.add_argument("output", type=Path, help="staging directory to create")
    parser.add_argument("--arch", default=platform.machine(), help="x86_64 or aarch64")
    parser.add_argument("--max-glibc", default=DEFAULT_MAX_GLIBC)
    parser.add_argument("--max-glibcxx", default=DEFAULT_MAX_GLIBCXX)
    parser.add_argument("--max-cxxabi", default=DEFAULT_MAX_CXXABI)
    args = parser.parse_args()

    expected_arch = check_programs.ARCHITECTURES.get(args.arch.lower(), args.arch)
    if expected_arch not in ("x86_64", "aarch64"):
        raise SystemExit(f"unsupported Linux architecture: {args.arch}")
    if not args.binary.is_file():
        raise SystemExit(f"binary not found: {args.binary}")

    stage = args.output.resolve()
    stage.mkdir(parents=True, exist_ok=False)

    executable = stage / "rawmakase-cli"
    shutil.copy2(args.binary, executable)
    executable.chmod(0o755)

    shutil.copy2(ROOT / "LICENSE", stage / "LICENSE")
    licenses = stage / "licenses"
    licenses.mkdir()
    for name in (
        "Adobe-DNG-SDK.txt",
        "Compact-ICC-Profiles-CC0.txt",
        "Lensfun-database-CC-BY-SA-3.0.txt",
    ):
        shutil.copy2(ROOT / "licenses" / name, licenses / name)

    # ONNX Runtime sits right beside `rawmakase-cli`, where
    # `rawmakase_inference::runtime::dirs_beside` discovers it lazily.
    ort_target = onnxruntime.fetch("linux", expected_arch, stage, licenses)

    check_elf(
        executable,
        expected_arch,
        CLI_SYSTEM,
        {"GLIBC": args.max_glibc},
    )
    check_elf(
        ort_target,
        expected_arch,
        RUNTIME_SYSTEM,
        {
            "GLIBC": args.max_glibc,
            "GLIBCXX": args.max_glibcxx,
            "CXXABI": args.max_cxxabi,
        },
    )

    print(stage)


if __name__ == "__main__":
    main()
