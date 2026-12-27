#!/usr/bin/env bash
# Checks that the extracted crates keep out what they are extracted to avoid:
# the app crate, the GPU and GUI stacks, and the native imaging libraries. Cargo
# already forbids a cycle back to the app; nothing else stops a leaf crate
# from gaining wgpu, egui or a C RAW library binding as a dependency.
#
#     scripts/crate-closures.sh
#
# The catalog's bundled SQLite (libsqlite3-sys) is intended and allowed. The
# renderer has wgpu for its GPU preview port. RAW files are read by
# RAWmakase's own decoders (rawmakase-raw) and color is managed in Rust
# (moxcms): no crate may bring a C RAW library (LibRaw) or Little CMS back,
# whether as a crate or linked by a build script. Export resolves system fonts and
# lists installed-font directories itself, so no GUI crate reaches it;
# only the app uses fastframe-fonts, for its interface.
#
# Resolves the workspace once via `cargo metadata --locked --all-features` as a
# monotonic superset of every crate's `--all-features` graph. Because Cargo
# features are strictly additive, a crate that passes under workspace-unified
# metadata is guaranteed to pass under `cargo tree -p <crate> --all-features`.
# Only the few crates where workspace feature unification introduces a forbidden
# edge (plus the two non-all-features checks) fall back to `cargo tree -p ...`,
# cutting ~48 sequential Cargo invocations down to ~9.
set -euo pipefail

python3 - <<'PY'
import json
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path.cwd()

GUI = r"egui.*|eframe|epaint|winit|fastframe-fonts|fastframe-icons|fastframe-titlebar|fastframe-theme|fastframe-text"
C_IMAGING = r"lcms2.*|.*lcms.*|libraw.*|.*-libraw.*|rsraw.*"
NATIVE = rf"rawmakase-decode|rawmakase-raw|{C_IMAGING}"
INFERENCE = r"rawmakase-inference|rawmakase-selection|rawmakase-faces|rawmakase-dust|rawmakase-upscale|ort.*"
WASM_RUNTIME = r"wasmtime.*|cranelift.*"
LEAF = rf"rawmakase|wgpu.*|naga|{GUI}|{NATIVE}|{INFERENCE}"
RAV1D_BUILD = r"cc|nasm-rs"
ENCODERS = r"zune-jpegxl|jixel"
APPS = r"sqlite.*|libsqlite3-sys|rusqlite|reqwest|ureq|hyper|isahc|curl.*|attohttpc"

status = 0


def run_capture(args, check=False):
    proc = subprocess.run(args, capture_output=True, text=True)
    if check and proc.returncode != 0:
        if proc.stderr:
            sys.stderr.write(proc.stderr)
        raise SystemExit(proc.returncode)
    return proc


def load_metadata(manifest_path=None):
    cmd = ["cargo", "metadata", "--locked", "--all-features", "--format-version", "1"]
    if manifest_path is not None:
        cmd.extend(["--manifest-path", str(manifest_path)])
    proc = run_capture(cmd)
    if proc.returncode != 0:
        if proc.stderr:
            sys.stderr.write(proc.stderr)
        return None
    return json.loads(proc.stdout)


def build_graph(meta):
    pkgs = {p["id"]: p for p in meta["packages"]}
    nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
    by_name = {}
    for mid in meta["workspace_members"]:
        by_name[pkgs[mid]["name"]] = mid
    return pkgs, nodes, by_name


def reachable_ids(root_id, nodes, kinds):
    seen = {root_id}
    stack = [root_id]
    while stack:
        cur = stack.pop()
        node = nodes.get(cur)
        if not node:
            continue
        for dep in node.get("deps", ()):
            dep_kinds = dep.get("dep_kinds") or []
            if not dep_kinds or any(dk.get("kind") in kinds for dk in dep_kinds):
                nxt = dep["pkg"]
                if nxt not in seen:
                    seen.add(nxt)
                    stack.append(nxt)
    return seen


def reachable_names(crate, pkgs, nodes, by_name, kinds=(None, "build")):
    root_id = by_name.get(crate)
    if root_id is None:
        raise SystemExit(f"workspace crate not found in cargo metadata: {crate}")
    return sorted({pkgs[pid]["name"] for pid in reachable_ids(root_id, nodes, kinds)})


def find_forbidden(names, forbidden, allowed=None):
    forb_re = re.compile(rf"^(?:{forbidden})$")
    allow_re = re.compile(rf"^(?:{allowed})$") if allowed else None
    return [n for n in names if forb_re.match(n) and not (allow_re and allow_re.match(n))]


def check_names(label, names, forbidden, allowed=None):
    global status
    found = find_forbidden(names, forbidden, allowed)
    if found:
        print(f"{label} must not depend on:", file=sys.stderr)
        for name in found:
            print(f"    {name}", file=sys.stderr)
        status = 1


_tree_cache = {}


def cargo_tree_names(crate, feature_args):
    key = (crate, tuple(feature_args))
    if key in _tree_cache:
        return _tree_cache[key]
    cmd = [
        "cargo",
        "tree",
        "--locked",
        "-p",
        crate,
        *feature_args,
        "--target",
        "all",
        "-e",
        "normal,build",
        "--prefix",
        "none",
        "--format",
        "{p}",
    ]
    proc = run_capture(cmd)
    if proc.returncode != 0:
        if proc.stderr:
            sys.stderr.write(proc.stderr)
        raise SystemExit(proc.returncode)
    names = sorted({line.split()[0] for line in proc.stdout.splitlines() if line.strip()})
    _tree_cache[key] = names
    return names


meta = load_metadata()
if meta is None:
    raise SystemExit(1)
pkgs, nodes, by_name = build_graph(meta)


def check(crate, forbidden, allowed=None):
    superset = reachable_names(crate, pkgs, nodes, by_name)
    if not find_forbidden(superset, forbidden, allowed):
        return
    # Workspace feature unification may enable optional deps on shared crates
    # that `crate` itself does not enable; confirm with exact `cargo tree`.
    exact = cargo_tree_names(crate, ["--all-features"])
    check_names(crate, exact, forbidden, allowed)


for crate in (
    "rawmakase-cancel",
    "rawmakase-pack",
    "rawmakase-fs",
    "rawmakase-tiff",
    "rawmakase-model",
    "rawmakase-interop",
    "rawmakase-editing",
    "rawmakase-catalog",
    "rawmakase-protocol",
):
    check(crate, rf"{LEAF}|{WASM_RUNTIME}")

for crate in (
    "rawmakase-extension-protocol",
    "rawmakase-extension",
    "rawmakase-extensions",
    "rawmakase-example",
    "rawmakase-midi",
    "rawmakase-s3-upload",
    "cargo-rawmakase",
):
    check(crate, LEAF)

for crate in ("rawmakase-extension-protocol", "rawmakase-extension", "rawmakase-extensions"):
    check(crate, WASM_RUNTIME)

check("rawmakase-filter-kernel", LEAF)
check(
    "rawmakase-engine",
    rf"rawmakase|rawmakase-catalog|rawmakase-export|{GUI}|{NATIVE}|{INFERENCE}|{WASM_RUNTIME}",
)

check(
    "rawmakase-decode",
    rf"rawmakase|rawmakase-catalog|rawmakase-export|cc|nasm.*|cmake|pkg-config|{ENCODERS}|{GUI}|{C_IMAGING}|{INFERENCE}|{WASM_RUNTIME}",
    RAV1D_BUILD,
)

# `cc` and `nasm-rs` may reach `rawmakase-decode` only through `rav1d`.
decode_ids = reachable_ids(by_name["rawmakase-decode"], nodes, (None, "build"))
for dep_name in ("cc", "nasm-rs"):
    dep_ids = {pid for pid in decode_ids if pkgs[pid]["name"] == dep_name}
    if not dep_ids:
        continue
    others = sorted({
        pkgs[pid]["name"]
        for pid in decode_ids
        if pkgs[pid]["name"] != "rav1d"
        and any(
            d["pkg"] in dep_ids
            and (not d.get("dep_kinds") or any(dk.get("kind") in (None, "build") for dk in d["dep_kinds"]))
            for d in nodes[pid].get("deps", ())
        )
    })
    if others:
        # Confirm with exact single-crate `cargo tree` in case workspace feature
        # unification pulled an unrelated parent of `cc`/`nasm-rs`.
        if dep_name not in cargo_tree_names("rawmakase-decode", ["--all-features"]):
            continue
        proc = run_capture([
            "cargo",
            "tree",
            "--locked",
            "-p",
            "rawmakase-decode",
            "--all-features",
            "--target",
            "all",
            "-e",
            "normal,build",
            "-i",
            dep_name,
            "--depth",
            "1",
            "--prefix",
            "none",
            "--format",
            "{p}",
        ])
        if proc.returncode != 0:
            if proc.stderr:
                sys.stderr.write(proc.stderr)
            raise SystemExit(proc.returncode)
        exact_others = sorted({
            line.split()[0]
            for line in proc.stdout.splitlines()[1:]
            if line.strip() and line.split()[0] != "rav1d"
        })
        if exact_others:
            print(f"rawmakase-decode may reach {dep_name} only through rav1d, not:", file=sys.stderr)
            for o in exact_others:
                print(f"    {o}", file=sys.stderr)
            status = 1

asm_features = sorted({
    f'rav1d feature "{feat}"'
    for pid, node in nodes.items()
    if pkgs[pid]["name"] == "rav1d"
    for feat in node.get("features", ())
    if feat.startswith("asm")
})
if asm_features:
    print("rav1d must be built without assembly:", file=sys.stderr)
    for feat in asm_features:
        print(f"    {feat}", file=sys.stderr)
    status = 1

check("rawmakase-export", rf"rawmakase|{GUI}|{C_IMAGING}|{INFERENCE}|{WASM_RUNTIME}")
check(
    "rawmakase-wasm",
    rf"rawmakase|rawmakase-app|rawmakase-catalog|rusqlite|libsqlite3-sys|sqlite.*|ureq|rustls.*|{GUI}|{C_IMAGING}|{INFERENCE}|{WASM_RUNTIME}",
)
check(
    "rawmakase-core",
    rf"rawmakase|rawmakase-extensions|rfd|emath|ecolor|ureq|rustls.*|{GUI}|{C_IMAGING}|{WASM_RUNTIME}",
)
check_names(
    "rawmakase-core",
    cargo_tree_names("rawmakase-core", ["--features", "edit,export,gpu-metal,gpu-vulkan,gpu-dx12"]),
    INFERENCE,
)
check(
    "rawmakase-cli",
    rf"rawmakase|rawmakase-app|rawmakase-catalog|rawmakase-editing|rawmakase-extensions|rawmakase-extension.*|rawmakase-selection|rawmakase-faces|rawmakase-dust|rawmakase-remote|rawmakase-ai-masks|rawmakase-mcp|rawmakase-midi|rawmakase-s3-upload|rawmakase-ctl|rawmakase-hdr-merge|rawmakase-pano|rusqlite|libsqlite3-sys|sqlite.*|rfd|emath|ecolor|{GUI}|{C_IMAGING}|{WASM_RUNTIME}",
)
check(
    "rawmakase-app",
    rf"rawmakase|rfd|emath|ecolor|wayland-.*|objc2-app-kit|{GUI}|rawmakase-mcp|rmcp.*|rawmakase-midi|midir|coremidi|alsa.*|rawmakase-s3-upload|rawmakase-ai-masks|rawmakase-selection|rawmakase-remote|{C_IMAGING}",
)
check_names(
    "rawmakase",
    cargo_tree_names("rawmakase", ["--no-default-features"]),
    rf"rfd|emath|ecolor|wayland-.*|objc2-app-kit|{GUI}",
)
check(
    "rawmakase-s3",
    rf"rawmakase|rawmakase-catalog|rawmakase-model|rawmakase-engine|rawmakase-decode|rawmakase-export|rusqlite|libsqlite3-sys|sqlite.*|rfd|emath|ecolor|wgpu.*|naga|{GUI}|{NATIVE}|{INFERENCE}",
)
check(
    "rawmakase-hdr-merge",
    rf"rawmakase|rawmakase-catalog|rawmakase-export|rawmakase-denoise|rawmakase-upscale|{GUI}|{C_IMAGING}|{INFERENCE}",
)
check(
    "rawmakase-pano",
    rf"rawmakase|rawmakase-catalog|rawmakase-export|rawmakase-denoise|rawmakase-upscale|{GUI}|{C_IMAGING}|{INFERENCE}",
)
check(
    "rawmakase-inference",
    rf"rawmakase|rawmakase-model|rawmakase-catalog|rawmakase-engine|rawmakase-export|rawmakase-interop|rawmakase-decode|rawmakase-protocol|rawmakase-selection|rawmakase-faces|rawmakase-dust|rawmakase-remote|wgpu.*|naga|{GUI}|{NATIVE}",
)
check(
    "rawmakase-denoise",
    rf"rawmakase|rawmakase-catalog|rawmakase-export|rawmakase-upscale|rawmakase-selection|rawmakase-faces|rawmakase-dust|rawmakase-remote|rawmakase-install|ureq|rustls.*|{GUI}|{C_IMAGING}",
)
check(
    "rawmakase-upscale",
    rf"rawmakase|rawmakase-catalog|rawmakase-export|rawmakase-denoise|rawmakase-selection|rawmakase-faces|rawmakase-dust|rawmakase-remote|rawmakase-install|ureq|rustls.*|{GUI}|{C_IMAGING}",
)
check(
    "rawmakase-install",
    rf"rawmakase|rawmakase-inference|rawmakase-selection|rawmakase-engine|rawmakase-decode|rawmakase-raw|rawmakase-interop|rawmakase-catalog|wgpu.*|naga|{GUI}|{NATIVE}|{INFERENCE}",
)
check(
    "rawmakase-faces",
    rf"rawmakase|rawmakase-model|rawmakase-catalog|rawmakase-engine|rawmakase-export|rawmakase-interop|rawmakase-decode|rawmakase-protocol|rawmakase-selection|rawmakase-remote|rawmakase-install|rawmakase-extension.*|ureq|rustls.*|wgpu.*|naga|{GUI}|{NATIVE}",
)
check(
    "rawmakase-selection",
    rf"rawmakase|rawmakase-model|rawmakase-catalog|rawmakase-engine|rawmakase-export|rawmakase-interop|rawmakase-decode|rawmakase-protocol|rawmakase-faces|rawmakase-remote|rawmakase-extension.*|wgpu.*|naga|{GUI}|{NATIVE}",
)
check(
    "rawmakase-dust",
    rf"rawmakase|rawmakase-model|rawmakase-catalog|rawmakase-engine|rawmakase-export|rawmakase-interop|rawmakase-decode|rawmakase-protocol|rawmakase-selection|rawmakase-faces|rawmakase-remote|rawmakase-extension.*|wgpu.*|naga|{GUI}|{NATIVE}|{WASM_RUNTIME}",
)
check(
    "rawmakase-remote",
    rf"rawmakase|rawmakase-model|rawmakase-catalog|rawmakase-engine|rawmakase-export|rawmakase-interop|rawmakase-decode|rawmakase-protocol|rawmakase-faces|wgpu.*|naga|{GUI}|{NATIVE}",
)
check(
    "rawmakase-ai-masks",
    rf"rawmakase|rawmakase-catalog|rawmakase-engine|rawmakase-export|rawmakase-interop|rawmakase-decode|rawmakase-faces|wgpu.*|naga|{GUI}|{NATIVE}",
)
check(
    "rawmakase-mcp",
    rf"rawmakase|rawmakase-cancel|rawmakase-fs|rawmakase-tiff|rawmakase-model|rawmakase-interop|rawmakase-catalog|rawmakase-engine|rawmakase-export|rawmakase-decode|rawmakase-remote|wgpu.*|naga|{GUI}|{NATIVE}|{INFERENCE}",
)
check("rawmakase", r"rawmakase-mcp|rmcp.*")
check("rawmakase", r"rawmakase-midi|midir|coremidi|alsa.*")
check("rawmakase", r"rawmakase-s3-upload")
check("rawmakase", r"rawmakase-ai-masks|rawmakase-selection|rawmakase-remote")
check(
    "rawmakase-raw",
    rf"rawmakase|rawmakase-model|rawmakase-interop|rawmakase-catalog|rawmakase-engine|rawmakase-export|rawmakase-decode|rawmakase-protocol|rawmakase-remote|wgpu.*|naga|cc|pkg-config|{GUI}|{C_IMAGING}|{INFERENCE}",
)
check(
    "rawmakase-tiff",
    rf"rawmakase|rawmakase-model|rawmakase-raw|rawmakase-decode|cc|pkg-config|{GUI}|{NATIVE}|{INFERENCE}",
)

# No crate of the workspace (normal, build or dev) reaches a C RAW library or Little CMS.
c_imaging_re = re.compile(rf"^(?:{C_IMAGING})$")
all_ws_names = sorted({pkgs[pid]["name"] for pid in nodes})
bad_c = [n for n in all_ws_names if c_imaging_re.match(n)]
if bad_c:
    print("No workspace crate may depend on a C RAW library or Little CMS:", file=sys.stderr)
    for name in bad_c:
        print(f"    {name}", file=sys.stderr)
    status = 1

# Nor does a build script link one: rawmakase-decode has no build script, and
# no other build script names LibRaw or Little CMS.
decode_toml = (ROOT / "crates/rawmakase-decode/Cargo.toml").read_text(encoding="utf-8")
if (ROOT / "crates/rawmakase-decode/build.rs").exists() or re.search(
    r"^[ \t]*(?:build|links)[ \t]*=|^\[(?:target\..*\.)?build-dependencies\]",
    decode_toml,
    re.M,
):
    print("rawmakase-decode must not have a build script or build dependencies", file=sys.stderr)
    status = 1

build_scripts = run_capture(["git", "ls-files", "*build.rs"], check=True).stdout.splitlines()
c_link_re = re.compile(r"libraw|lcms|raw_r|rustc-link-lib=(?:dylib=|static=)?(?:raw|lcms)", re.I)
linking = [p for p in build_scripts if p and c_link_re.search((ROOT / p).read_text(encoding="utf-8", errors="ignore"))]
if linking:
    print("Build scripts must not link a C RAW library or Little CMS:", file=sys.stderr)
    for p in linking:
        print(f"    {p}", file=sys.stderr)
    status = 1

# The app and export reach the decoders only through rawmakase-decode's raw
# adapter: no direct dependency and no rawmakase_raw path anywhere else.
manifest_globs = [ROOT / "Cargo.toml"]
for sub in ("crates", "tools", "extensions"):
    manifest_globs.extend(sorted((ROOT / sub).glob("*/Cargo.toml")))
for manifest in manifest_globs:
    rel = manifest.relative_to(ROOT).as_posix()
    if rel.startswith(("crates/rawmakase-decode/", "crates/rawmakase-raw/")):
        continue
    if re.search(r"^rawmakase-raw", manifest.read_text(encoding="utf-8"), re.M):
        print(
            f"{rel} must not depend on rawmakase-raw (only rawmakase-decode's raw adapter uses it)",
            file=sys.stderr,
        )
        status = 1

grep_proc = run_capture(["git", "grep", "-l", "--untracked", "rawmakase_raw::", "--", "*.rs"])
bad_raw_paths = [
    p
    for p in grep_proc.stdout.splitlines()
    if re.match(r"^(?:src|crates|tools|extensions|examples|tests)/", p)
    and not p.startswith(("crates/rawmakase-decode/src/raw/", "crates/rawmakase-raw/"))
]
if bad_raw_paths:
    print("rawmakase_raw is used outside rawmakase-decode's raw adapter:", file=sys.stderr)
    for p in bad_raw_paths:
        print(f"    {p}", file=sys.stderr)
    status = 1

# The reference apps (examples/*/, each a workspace of its own) link the
# library as a stranger's app would, read from each one's own lock file.
example_manifests = [
    p
    for p in run_capture(["git", "ls-files", "examples/*/Cargo.toml"], check=True).stdout.splitlines()
    if p
]
example_forbidden = (
    rf"rawmakase|rawmakase-extensions|rawmakase-catalog|rfd|emath|ecolor|{GUI}|{C_IMAGING}|{INFERENCE}|{APPS}|{WASM_RUNTIME}"
)
for manifest in example_manifests:
    ex_meta = load_metadata(manifest_path=manifest)
    if ex_meta is None:
        print(f"{manifest}: its tree can't be read from its lock file", file=sys.stderr)
        status = 1
        continue
    ex_pkgs, ex_nodes, _ = build_graph(ex_meta)
    ex_ids = set()
    for mid in ex_meta["workspace_members"]:
        ex_ids |= reachable_ids(mid, ex_nodes, (None, "build"))
    ex_names = sorted({ex_pkgs[pid]["name"] for pid in ex_ids})
    if find_forbidden(ex_names, example_forbidden):
        proc = run_capture([
            "cargo",
            "tree",
            "--locked",
            "--manifest-path",
            manifest,
            "--all-features",
            "--target",
            "all",
            "-e",
            "normal,build",
            "--prefix",
            "none",
            "--format",
            "{p}",
        ])
        if proc.returncode != 0:
            if proc.stderr:
                sys.stderr.write(proc.stderr)
            print(f"{manifest}: its tree can't be read from its lock file", file=sys.stderr)
            status = 1
            continue
        exact_names = sorted({line.split()[0] for line in proc.stdout.splitlines() if line.strip()})
        check_names(manifest, exact_names, example_forbidden)
    deps = sorted(set(re.findall(r"^rawmakase-[a-z-]+", (ROOT / manifest).read_text(encoding="utf-8"), re.M)))
    if deps != ["rawmakase-core"]:
        print(f"{manifest} names one RAWmakase crate, rawmakase-core, not: {' '.join(deps)}", file=sys.stderr)
        status = 1

if status == 0:
    print(
        "The extracted crates depend on no app, GPU, GUI or native imaging crate beyond their own, "
        "and nothing links a C RAW library or Little CMS."
    )
sys.exit(status)
PY
