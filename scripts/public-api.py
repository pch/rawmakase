#!/usr/bin/env python3
"""The library's public items, listed by cargo-public-api and compared with
crates/rawmakase-core/public-api.txt (CI's "Library's public items" job).

    python3 scripts/public-api.py          # compare
    python3 scripts/public-api.py --bless  # write the listing after a change

The listing is the library with every feature that builds on Linux: what a
gpu-metal or gpu-dx12 build adds is gpu-vulkan's. It also checks that every
type an item names from a crate under the library is one an app can name from
it: re-exported by the library, under its own name or in its `wgpu`.

rustdoc's JSON, which cargo-public-api reads, is a nightly toolchain's: the
one named here, whose format the pinned cargo-public-api reads. A change to
the listing is a change to the library's surface, and is noted in the guide's
changes list (docs/embedding.md).
"""
import re
import subprocess
import sys
from pathlib import Path

NIGHTLY = "nightly-2026-11-02"
FEATURES = "ai-denoise,gpu-vulkan"
LISTING = Path(__file__).resolve().parent.parent / "crates/rawmakase-core/public-api.txt"
# A path into a crate under the library, as rustdoc prints a re-exported type.
FOREIGN = re.compile(r"\b((?:rawmakase_(?!core\b)[a-z_]+|wgpu[a-z_]*)(?:::[A-Za-z0-9_]+)+)")


def listed() -> str:
    return subprocess.run(
        ["cargo", f"+{NIGHTLY}", "public-api", "-p", "rawmakase-core",
         "--features", FEATURES, "-ss", "--color", "never"],
        check=True, capture_output=True, text=True,
    ).stdout


def unnameable(listing: str) -> list[str]:
    """The foreign types items name that the library doesn't re-export."""
    reexported = set(re.findall(r"^pub use rawmakase_core::(\w+)$", listing, re.M))
    found = set()
    for path in FOREIGN.findall(listing):
        crate, name = path.split("::")[0], path.split("::")[-1]
        if crate.startswith("wgpu") and "wgpu" in reexported:
            continue
        if name not in reexported:
            found.add(path)
    return sorted(found)


def main() -> int:
    listing = listed()
    missing = unnameable(listing)
    for path in missing:
        print(f"An item names {path}, which an app can't name from rawmakase-core: re-export it")
    if "--bless" in sys.argv[1:]:
        LISTING.write_text(listing)
        return 1 if missing else 0
    if listing != LISTING.read_text():
        old, new = set(LISTING.read_text().splitlines()), set(listing.splitlines())
        for line in sorted(old - new):
            print(f"- {line}")
        for line in sorted(new - old):
            print(f"+ {line}")
        print("\nThe library's public items changed. If that is intended, note it in")
        print("docs/embedding.md's changes and run python3 scripts/public-api.py --bless.")
        return 1
    if not missing:
        print(f"{len(listing.splitlines())} public items, as listed; each names only what an app can.")
    return 1 if missing else 0


if __name__ == "__main__":
    sys.exit(main())
