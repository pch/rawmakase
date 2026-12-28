#!/usr/bin/env python3
"""Dependency ratchet for the top-level modules of the library crate.

Production code in `src/<module>` may use another top-level module only when
`scripts/deps-allowed.txt` lists that edge. `check` fails on an edge missing
from the list, so no new dependency appears unnoticed, and on a listed edge the
code no longer has, so a removed dependency cannot quietly come back. It also
fails on a cycle, and on a module reaching, through any chain, one that
`scripts/deps-closures.txt` says it never may (the edit's values never reach
the RAW decoders or the renderer). The target layering is in docs/architecture.md.

`check` also reads the workspace's crates from `cargo metadata` (no build, no network)
and fails when a crate depends,
directly or through others, on a workspace crate `scripts/deps-crates.txt` says it
never may (the model never on the renderer, the RAW decoders on no edit).
It also runs `scripts/ambient.py check`, the ratchet on what the library's
crates read from the environment.

    python3 scripts/deps.py check    # what CI runs
    python3 scripts/deps.py report   # every edge with its sites, and the cycles
    python3 scripts/deps.py write    # rewrite the allow-list from the code

The top-level module scan reads `crate::` paths, `use` trees and `super::` chains
that climb to the crate root; comments, string literals and test code (`tests.rs`
files and `#[cfg(test)]` items) are ignored there. Method calls on values of
another module's types are not paths, so they are not seen.

`check` also enforces:
- `WINDOW_FREE_MODULES` (production code): forbids GUI/windowing crates
  (`egui`, `eframe`, `winit`, `rfd`, `fastframe-{fonts,icons,titlebar,theme,text}`,
  etc.) in all window-free top-level modules.
- `CATALOG_FREE_MODULES` (production code): forbids direct paths to
  `rawmakase_catalog` and `rawmakase_editing` in the catalog-free headless
  modules (`environment`, `session`, `thumbnail`, `denoise_command`,
  `render_command`).
- `scripts/deps-app-core.txt` (`check_app_core`): bidirectional closure ratchet
  inside `src/app/` covering production code AND all `#[cfg(test)]` items (both
  inline test blocks and out-of-line test files, resolving `#[path]` attributes).
  Listed files may only import from, and only `impl` types defined in, listed
  files and layers below `app`, and must never reach GUI crates or
  `window_platform`. Unlisted files may not inherent-`impl` or foreign/listed-trait
  `impl` types defined in listed files (including through glob imports, type
  aliases, `dyn Trait`, and fundamental wrappers `Box`/`Pin`). Textual
  `macro_rules!` inherited from an unlisted parent module without a path and
  function-body-local `type` aliases are known static-analysis limits.
"""
import re
import sys
import json
import subprocess
from collections import defaultdict
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SRC = ROOT / "src"
ALLOWED = ROOT / "scripts" / "deps-allowed.txt"
CLOSURES = ROOT / "scripts" / "deps-closures.txt"
APP_ALLOWED = ROOT / "scripts" / "deps-app-allowed.txt"
APP_CLOSURES = ROOT / "scripts" / "deps-app-closures.txt"
CRATE_RULES = ROOT / "scripts" / "deps-crates.txt"
APP_CORE = ROOT / "scripts" / "deps-app-core.txt"

# GUI crates that listed app-core files (and all of their `#[cfg(test)]` code)
# must never reach. `fastframe_update` is intentionally omitted and allowed.
FORBIDDEN_APP_CORE_CRATES = frozenset({
    "egui",
    "eframe",
    "winit",
    "rfd",
    "epaint",
    "ecolor",
    "emath",
    "egui_extras",
    "egui_kittest",
    "egui_wgpu",
    "egui_winit",
    "fastframe_fonts",
    "fastframe_icons",
    "fastframe_titlebar",
    "fastframe_theme",
    "fastframe_text",
})

# Top-level root modules that listed app-core files must never reach.
FORBIDDEN_APP_CORE_MODULES = frozenset({"window_platform"})

# Top-level root modules whose production code must stay completely free of GUI
# and windowing crates (`FORBIDDEN_APP_CORE_CRATES`). The other window-free
# modules (`platform`, `session`, `catalog_environment`, `catalog_session`,
# `merge_hdr`, `merge_pano`, `diagnostics`, `updates`, and the headless desktop
# core) now live in `crates/rawmakase-app` and are enforced by Cargo,
# `scripts/crate-closures.sh`, and `check_app_crate`.
WINDOW_FREE_MODULES = (
    "denoise_command",
    "catalog_command",
    "merge_command",
    "pano_command",
    "comparison",
)

# Catalog-free top-level modules remaining in the root crate whose production
# code must never directly reference catalog or editing crates.
CATALOG_FREE_MODULES = (
    "denoise_command",
)

FORBIDDEN_CATALOG_FREE_CRATES = frozenset({
    "rawmakase_catalog",
    "rawmakase_editing",
})


def blank(text):
    """Replace every character except newlines with a space, keeping line numbers."""
    if "\n" not in text:
        return " " * len(text)
    return "\n".join(" " * len(line) for line in text.split("\n"))


def _blank_spans(code, spans):
    """Replace each `(start, end)` span in `code` with spaces (keeping newlines)."""
    if not spans:
        return code
    out = []
    pos = 0
    for a, b in sorted(spans):
        if a < pos:
            a = pos
        if b <= a:
            continue
        if a > pos:
            out.append(code[pos:a])
        out.append(blank(code[a:b]))
        pos = b
    if pos < len(code):
        out.append(code[pos:])
    return "".join(out)


_STRIP_TOKEN = re.compile(
    r"//[^\n]*"
    r"|/\*"
    r'|\b[bc]?r(#*)"'
    r'|"(?:\\[\s\S]|[^"\\])*"'
    r"|'(?:\\(?:x[0-9a-fA-F]{2}|u\{[0-9a-fA-F_]+\}|[^\n])|[^'\\\n])'"
)


_FAST_STRIP_RE = re.compile(
    r"//[^\n]*"
    r'|"(?:\\[\s\S]|[^"\\])*"'
    r"|'(?:\\(?:x[0-9a-fA-F]{2}|u\{[0-9a-fA-F_]+\}|[^\n])|[^'\\\n])'"
)


def _blank_match(m):
    s = m.group(0)
    if "\n" not in s:
        return " " * len(s)
    return "\n".join(" " * len(line) for line in s.split("\n"))


def strip_comments_and_literals(text):
    """Blank comments, string literals and char literals, so only code is scanned."""
    if "/*" not in text and 'r"' not in text and "r#" not in text:
        return _FAST_STRIP_RE.sub(_blank_match, text)
    out = []
    pos, n = 0, len(text)
    while pos < n:
        m = _STRIP_TOKEN.search(text, pos)
        if not m:
            out.append(text[pos:])
            break
        start = m.start()
        if start > pos:
            out.append(text[pos:start])
        tok = m.group(0)
        if tok == "/*":
            depth, end = 1, m.end()
            while end < n and depth:
                nxt = text.find("/*", end)
                cls = text.find("*/", end)
                if cls < 0:
                    end = n
                    break
                if 0 <= nxt < cls:
                    depth += 1
                    end = nxt + 2
                else:
                    depth -= 1
                    end = cls + 2
        elif m.group(1) is not None:
            close = '"' + m.group(1)
            end = text.find(close, m.end())
            end = n if end < 0 else end + len(close)
        else:
            end = m.end()
        out.append(blank(text[start:end]))
        pos = end
    return "".join(out)


def strip_comments_keep_strings(text):
    """Blank comments only, preserving string literals (for reading `#[path = "..."]`)."""
    out = []
    pos, n = 0, len(text)
    while pos < n:
        m = _STRIP_TOKEN.search(text, pos)
        if not m:
            out.append(text[pos:])
            break
        start = m.start()
        if start > pos:
            out.append(text[pos:start])
        tok = m.group(0)
        if tok.startswith("//"):
            end = m.end()
            out.append(blank(text[start:end]))
        elif tok == "/*":
            depth, end = 1, m.end()
            while end < n and depth:
                nxt = text.find("/*", end)
                cls = text.find("*/", end)
                if cls < 0:
                    end = n
                    break
                if 0 <= nxt < cls:
                    depth += 1
                    end = nxt + 2
                else:
                    depth -= 1
                    end = cls + 2
            out.append(blank(text[start:end]))
        elif m.group(1) is not None:
            close = '"' + m.group(1)
            end = text.find(close, m.end())
            end = n if end < 0 else end + len(close)
            out.append(text[start:end])
        else:
            end = m.end()
            out.append(text[start:end])
        pos = end
    return "".join(out)


_RAW_CACHE = {}
_STRIPPED_CACHE = {}


def clear_caches():
    """Clear both raw and stripped file caches."""
    _RAW_CACHE.clear()
    _STRIPPED_CACHE.clear()


def read_raw(path):
    """Cached raw UTF-8 text for `path`."""
    cached = _RAW_CACHE.get(path)
    if cached is None:
        cached = path.read_text(encoding="utf-8")
        _RAW_CACHE[path] = cached
    return cached


def read_stripped(path):
    """Cached `strip_comments_and_literals` for `path`."""
    cached = _STRIPPED_CACHE.get(path)
    if cached is None:
        # Refresh raw text too if a caller cleared `_STRIPPED_CACHE` directly.
        raw = path.read_text(encoding="utf-8")
        _RAW_CACHE[path] = raw
        cached = strip_comments_and_literals(raw)
        _STRIPPED_CACHE[path] = cached
    return cached


_BRACE_RE = re.compile(r"[{}]")
_ATTR_END_RE = re.compile(r"[()\[\]{};,]")


def after_closing_brace(code, open_brace):
    """Position just after the brace that closes the one at `open_brace`."""
    depth = 0
    for m in _BRACE_RE.finditer(code, open_brace):
        depth += 1 if m.group(0) == "{" else -1
        if depth == 0:
            return m.end()
    return len(code)


def attributed_end(code, start):
    """End of what an attribute at `start` applies to: an item's `;` or closing
    brace, a field's, variant's or match arm's `,`, or the end of the block
    around it."""
    depth = 0
    for m in _ATTR_END_RE.finditer(code, start):
        ch = m.group(0)
        if ch in "([{":
            depth += 1
        elif ch in ")]}":
            depth -= 1
            if depth < 0:
                return m.start()
            if depth == 0 and ch == "}":
                return m.end()
        elif depth == 0:
            return m.end()
    return len(code)


TEST_ATTRIBUTE = re.compile(r"#\[cfg\((?:test|all\([^()]*\btest\b[^()]*\))\)\]")


def test_spans(code):
    """Spans of `#[cfg(test)]` items: inline modules, functions, imports, impls."""
    return [(m.start(), attributed_end(code, m.end())) for m in TEST_ATTRIBUTE.finditer(code)]


def test_module_files(src_dir=SRC):
    """Files declared as `#[cfg(test)] mod name;`, and directories under them."""
    paths = set()
    decl_re = re.compile(
        TEST_ATTRIBUTE.pattern + r"\s*(?:#\[[^\]]*\]\s*)*(?:pub(?:\([^)]*\))?\s+)?mod\s+(\w+)\s*;"
    )
    for path in src_dir.rglob("*.rs"):
        raw = read_raw(path)
        if "#[cfg(" not in raw or "mod" not in raw:
            continue
        code = read_stripped(path)
        parent = path.parent if path.name in ("mod.rs", "lib.rs", "main.rs") else path.with_suffix("")
        for m in decl_re.finditer(code):
            name = m.group(1)
            paths.update({parent / f"{name}.rs", parent / name})
    return paths


def is_test_file(path, test_paths):
    if path.name == "tests.rs" or path.name.endswith("_tests.rs"):
        return True
    if not test_paths:
        return False
    return path in test_paths or any(p in test_paths for p in path.parents)


def top_level_modules(src_dir=SRC):
    """Modules declared in `src_dir/lib.rs`, which are the nodes of the graph."""
    code = strip_comments_and_literals((src_dir / "lib.rs").read_text(encoding="utf-8"))
    return sorted(re.findall(r"^\s*(?:pub(?:\([^)]*\))?\s+)?mod\s+(\w+)\s*;", code, re.M))


def crate_modules(src_dir=SRC):
    """Modules `src_dir/lib.rs` re-exports from the workspace's crates (`pub use
    rawmakase_engine::develop;`, or a whole crate, `use rawmakase_editing as
    edit_session;`). Cargo builds those crates on their own, so they are no nodes
    of the allow-listed graph, but closure rules may still forbid them."""
    code = strip_comments_and_literals((src_dir / "lib.rs").read_text(encoding="utf-8"))
    names = []
    for m in re.finditer(r"^\s*(?:pub(?:\([^)]*\))?\s+)?use\s+rawmakase_\w+\s*(?:::\s*(\{[^}]*\}|\w+)|as\s+(\w+))\s*;", code, re.M):
        names += re.findall(r"\w+", m.group(1) or m.group(2))
    return sorted(set(names) - {"self"})


_INLINE_MOD_OPEN = re.compile(r"\bmod\s+\w+\s*\{")


def _inline_module_depth_events(code):
    """Sorted `(pos, depth)` events for inline `mod name { ... }` blocks, or `None` if none."""
    opens = {m.end() - 1 for m in _INLINE_MOD_OPEN.finditer(code)}
    if not opens:
        return None
    events = [(0, 0)]
    stack, braces = [], 0
    for m in _BRACE_RE.finditer(code):
        i = m.start()
        if m.group(0) == "{":
            braces += 1
            if i in opens:
                stack.append(braces)
                events.append((i, len(stack)))
        else:
            if stack and stack[-1] == braces:
                stack.pop()
                events.append((i, len(stack)))
            braces -= 1
    return events


def _depth_at(events, pos):
    if events is None:
        return 0
    lo, hi = 0, len(events)
    while lo + 1 < hi:
        mid = (lo + hi) // 2
        if events[mid][0] <= pos:
            lo = mid
        else:
            hi = mid
    return events[lo][1]


def inline_module_depth(code):
    """For each position, how many inline `mod name { ... }` blocks enclose it."""
    events = _inline_module_depth_events(code)
    if events is None:
        return [0] * len(code)
    depths = []
    cur = 0
    prev = 0
    for pos, d in events[1:]:
        depths.extend([cur] * (pos - prev))
        cur = d
        prev = pos
    depths.extend([cur] * (len(code) - prev))
    return depths


def group_heads(body):
    """First segment of each top-level entry of a `{...}` use group."""
    heads, depth, current = [], 0, ""
    for ch in body + ",":
        if ch == "," and depth == 0:
            if current.strip():
                heads.append(re.split(r"::|\s", current.strip())[0])
            current = ""
            continue
        depth += {"{": 1, "}": -1}.get(ch, 0)
        current += ch
    return heads


def heads_after(code, match):
    """Module names a path reaches: one name, or every head of a `{...}` group."""
    if match.group("group"):
        open_brace = match.end() - 1
        return group_heads(code[open_brace + 1 : after_closing_brace(code, open_brace) - 1])
    return [match.group("name")]


ROOT_PATH = re.compile(r"(?<![\w$])crate\s*::\s*(?:(?P<group>\{)|(?P<name>\w+))")
SUPER_PATH = re.compile(r"(?<![\w:])(?P<supers>(?:super\s*::\s*)+)(?:(?P<group>\{)|(?P<name>\w+))")


def production_edges(with_crates=False, src_dir=SRC, root=ROOT):
    """{(from, to): [site, ...]} for every production use of another module, and
    with `with_crates` of a module re-exported from a workspace crate."""
    modules = set(top_level_modules(src_dir))
    targets = modules | set(crate_modules(src_dir)) if with_crates else modules
    test_paths = test_module_files(src_dir)
    edges = defaultdict(list)
    other_targets = {mod: tuple(sorted(targets - {mod})) for mod in modules}
    for path in sorted(src_dir.rglob("*.rs")):
        parts = path.relative_to(src_dir).with_suffix("").parts
        if parts[-1] == "mod":
            parts = parts[:-1]
        source = parts[0]
        if source not in modules or is_test_file(path, test_paths):
            continue
        raw = read_raw(path)
        if "crate" not in raw and "super" not in raw:
            continue
        if not any(t in raw for t in other_targets[source]):
            continue
        code = read_stripped(path)
        hits = []
        if "crate" in code:
            for m in ROOT_PATH.finditer(code):
                hits += [(m.start(), head) for head in heads_after(code, m)]
        super_matches = list(SUPER_PATH.finditer(code)) if "super" in code else []
        if super_matches:
            depth_events = _inline_module_depth_events(code)
            for m in super_matches:
                if m.group("supers").count("super") == len(parts) + _depth_at(depth_events, m.start()):
                    hits += [(m.start(), head) for head in heads_after(code, m)]
        if not hits:
            continue
        relevant = [(pos, tgt) for pos, tgt in hits if tgt != source and tgt in targets]
        if not relevant:
            continue
        excluded = test_spans(code)
        for position, target in relevant:
            if any(start <= position < end for start, end in excluded):
                continue
            line = code.count("\n", 0, position) + 1
            edges[(source, target)].append(f"{path.relative_to(root)}:{line}")
    return edges


def cycles(edges):
    """Strongly connected components with more than one module (Tarjan)."""
    graph = defaultdict(set)
    for source, target in edges:
        graph[source].add(target)
    index, low, stack, on_stack, found = {}, {}, [], set(), []

    def visit(node):
        index[node] = low[node] = len(index)
        stack.append(node)
        on_stack.add(node)
        for next_node in sorted(graph[node]):
            if next_node not in index:
                visit(next_node)
                low[node] = min(low[node], low[next_node])
            elif next_node in on_stack:
                low[node] = min(low[node], index[next_node])
        if low[node] == index[node]:
            component = []
            while not component or component[-1] != node:
                component.append(stack.pop())
                on_stack.discard(component[-1])
            if len(component) > 1:
                found.append(sorted(component))

    for node in sorted(set(graph) | {t for ts in graph.values() for t in ts}):
        if node not in index:
            visit(node)
    return found


def edge_line(edge):
    return f"{edge[0]} -> {edge[1]}"


def read_allowed(path=ALLOWED):
    lines = path.read_text(encoding="utf-8").splitlines()
    entries = [line.split("#")[0].strip() for line in lines]
    return {tuple(part.strip() for part in e.split("->")) for e in entries if e}


def reaches(edges, module):
    """Every module `module` uses, directly or through others."""
    graph = defaultdict(set)
    for source, target in edges:
        graph[source].add(target)
    seen, todo = set(), [module]
    while todo:
        for target in graph[todo.pop()]:
            if target not in seen:
                seen.add(target)
                todo.append(target)
    return seen


def read_closures(path=CLOSURES):
    """(module, forbidden modules) from a closures file: `catalog never raw develop`."""
    return read_rules(path)


def path_to(edges, source, target):
    """One chain of modules from `source` to `target`, for the message."""
    graph = defaultdict(set)
    for a, b in edges:
        graph[a].add(b)
    previous, todo = {source: None}, [source]
    while todo:
        node = todo.pop(0)
        for next_node in sorted(graph[node]):
            if next_node not in previous:
                previous[next_node] = node
                todo.append(next_node)
    chain, node = [], target
    while node is not None:
        chain.append(node)
        node = previous[node]
    return " -> ".join(reversed(chain))


def check_closures(edges, src_dir=SRC, closures_path=CLOSURES, root=ROOT):
    broken = 0
    known = set(top_level_modules(src_dir)) | set(crate_modules(src_dir))
    for module, forbidden in read_closures(closures_path):
        for name in [module, *forbidden]:
            if name not in known:
                print(f"{closures_path.relative_to(root)} names {name}, which is no top-level module")
                broken += 1
        reached = reaches(edges, module)
        for other in forbidden:
            if other in reached:
                print(f"{module} must not reach {other}, but does: {path_to(edges, module, other)}")
                broken += 1
    return broken


def read_rules(path):
    """(name, forbidden names) from a rules file: `catalog never raw develop`."""
    rules = []
    for line in path.read_text(encoding="utf-8").splitlines():
        words = line.split("#")[0].split()
        if words:
            if len(words) < 3 or words[1] != "never":
                sys.exit(f"{path.relative_to(ROOT)}: expected `name never other...`: {line}")
            rules.append((words[0], words[2:]))
    return rules


def workspace_crates():
    """{crate: {workspace crates it depends on}}: normal and build dependencies, on
    every platform. Dev-dependencies are left out: they build only the crate's own
    tests. Cargo resolves membership, inherited and renamed dependencies."""
    out = subprocess.run(
        ["cargo", "metadata", "--format-version", "1", "--no-deps", "--offline"],
        cwd=ROOT, capture_output=True, text=True,
    )
    if out.returncode:
        sys.exit(f"cargo metadata failed:\n{out.stderr}")
    packages = json.loads(out.stdout)["packages"]
    names = {p["name"] for p in packages}
    return {
        p["name"]: {d["name"] for d in p["dependencies"] if d["kind"] != "dev" and d["name"] in names}
        for p in packages
    }


def check_crates():
    """Crate rules from deps-crates.txt against the Cargo.toml files."""
    graph = workspace_crates()
    edges = {(a, b) for a, deps in graph.items() for b in deps}
    broken = 0
    rules = read_rules(CRATE_RULES)
    for crate, forbidden in rules:
        for name in [crate, *forbidden]:
            if name not in graph:
                print(f"{CRATE_RULES.relative_to(ROOT)} names {name}, which is no workspace crate")
                broken += 1
        reached = reaches(edges, crate)
        for other in forbidden:
            if other in reached:
                print(f"{crate} must not depend on {other}, but does: {path_to(edges, crate, other)}")
                broken += 1
    return broken, len(rules)


# ---------------------------------------------------------------------------
# Bidirectional closure ratchet inside `src/app/` (scripts/deps-app-core.txt)
# ---------------------------------------------------------------------------

_CFG_ATTR = re.compile(r"#\[\s*cfg\s*\(([^]]*)\)\s*\]", re.S)
_PATH_ATTR = re.compile(r'#\[\s*path\s*=\s*"([^"]+)"\s*\]')
_PUB_IN = re.compile(r"\bpub\s*\(\s*in\s+[^)]+\)")


def _split_cfg_arms(text):
    arms, depth, cur = [], 0, ""
    for ch in text + ",":
        if ch == "," and depth == 0:
            if cur.strip():
                arms.append(" ".join(cur.split()))
            cur = ""
            continue
        depth += {"(": 1, ")": -1}.get(ch, 0)
        cur += ch
    return arms


def _is_test_cfg_pred(pred):
    pred = " ".join(pred.split())
    if pred == "test":
        return True
    if pred.startswith("all(") and pred.endswith(")"):
        return any(_is_test_cfg_pred(arm) for arm in _split_cfg_arms(pred[4:-1]))
    if pred.startswith("any(") and pred.endswith(")"):
        arms = _split_cfg_arms(pred[4:-1])
        return bool(arms) and all(_is_test_cfg_pred(arm) for arm in arms)
    return False


def _attrs_have_test_cfg(attrs_text):
    return any(_is_test_cfg_pred(m.group(1)) for m in _CFG_ATTR.finditer(attrs_text))


def _scan_inline_modules(code):
    """Return sorted brace events `(pos, inline_stack_tuple, brace_depth)` for `code`."""
    opens = {}
    for m in re.finditer(r"\bmod\s+(\w+)\s*\{", code):
        opens[m.end() - 1] = m.group(1)
    events = [(0, (), 0)]
    stack = []
    braces = 0
    for m in _BRACE_RE.finditer(code):
        i = m.start()
        if m.group(0) == "{":
            braces += 1
            if i in opens:
                stack.append((braces, opens[i]))
            events.append((i + 1, tuple(name for _, name in stack), braces))
        else:
            if stack and stack[-1][0] == braces:
                stack.pop()
            braces -= 1
            events.append((i + 1, tuple(name for _, name in stack), braces))
    return events


def _state_at(events, pos):
    """`(inline_stack_tuple, brace_depth)` at character index `pos`."""
    lo, hi = 0, len(events)
    while lo + 1 < hi:
        mid = (lo + hi) // 2
        if events[mid][0] <= pos:
            lo = mid
        else:
            hi = mid
    return events[lo][1], events[lo][2]


def _extract_leading_attrs(text, item_start):
    """Collect consecutive `#[...]` outer attributes immediately preceding `item_start`."""
    pos = item_start
    spans = []
    while True:
        j = pos - 1
        while j >= 0 and text[j].isspace():
            j -= 1
        if j < 0 or text[j] != "]":
            break
        depth = 0
        k = j
        while k >= 0:
            if text[k] == "]":
                depth += 1
            elif text[k] == "[":
                depth -= 1
                if depth == 0:
                    break
            k -= 1
        if k <= 0 or text[k - 1] != "#":
            break
        spans.append((k - 1, j + 1))
        pos = k - 1
    spans.reverse()
    return "".join(text[a:b] for a, b in spans)


_MOD_DECL_RE = re.compile(r"(?<![\w:])(?:pub(?:\s*\([^)]*\))?\s+)?mod\s+(\w+)\s*;")


def _mod_declarations(path, raw_text):
    """Yield `(mod_name, inline_stack, path_attr, is_cfg_test, line)` for every `mod name;`."""
    if "mod" not in raw_text:
        return
    stripped = _STRIPPED_CACHE.get(path)
    if stripped is None:
        stripped = strip_comments_and_literals(raw_text)
        _STRIPPED_CACHE[path] = stripped
    matches = list(_MOD_DECL_RE.finditer(stripped))
    if not matches:
        return
    with_strings = strip_comments_keep_strings(raw_text)
    events = _scan_inline_modules(stripped)
    for m in matches:
        stack, depth = _state_at(events, m.start())
        if depth != len(stack):
            # Ignore `mod` inside a function/block body.
            continue
        attrs = _extract_leading_attrs(with_strings, m.start())
        path_match = _PATH_ATTR.search(attrs)
        path_attr = path_match.group(1) if path_match else None
        is_cfg_test = _attrs_have_test_cfg(attrs)
        line = stripped.count("\n", 0, m.start()) + 1
        yield m.group(1), stack, path_attr, is_cfg_test, line


def _resolve_mod_file(declaring_file, mod_name, inline_stack, path_attr):
    is_mod_rs = declaring_file.name in ("mod.rs", "lib.rs", "main.rs")
    if path_attr is not None:
        if not inline_stack:
            base = declaring_file.parent
        else:
            root_dir = declaring_file.parent if is_mod_rs else declaring_file.with_suffix("")
            base = root_dir.joinpath(*inline_stack)
        candidate = (base / path_attr).resolve()
        return candidate if candidate.is_file() else None
    root_dir = declaring_file.parent if is_mod_rs else declaring_file.with_suffix("")
    base = root_dir.joinpath(*inline_stack) if inline_stack else root_dir
    direct = (base / f"{mod_name}.rs").resolve()
    if direct.is_file():
        return direct
    nested = (base / mod_name / "mod.rs").resolve()
    if nested.is_file():
        return nested
    return None


def build_app_tree(root=ROOT, src=SRC):
    """Walk `src/app/mod.rs` and resolve every `mod name;` (including `#[cfg(test)]`
    and `#[path = "..."]`), attributing out-of-line test files to their declaring file."""
    app_mod = (src / "app" / "mod.rs").resolve()
    module_files = {}  # mod_path tuple -> Path
    file_module = {}  # Path -> mod_path tuple
    children = defaultdict(list)  # Path -> [(mod_name, child_path, is_cfg_test, line)]
    test_owner = {}  # out-of-line test Path -> declaring non-test Path
    missing_mods = []  # (declaring_path, line, mod_name, path_attr)

    def visit(file_path, mod_path, owner_if_test):
        if file_path in file_module:
            return
        file_module[file_path] = mod_path
        module_files[mod_path] = file_path
        if owner_if_test is not None:
            test_owner[file_path] = owner_if_test
        raw = read_raw(file_path)
        for mod_name, inline_stack, path_attr, is_cfg_test, line in _mod_declarations(file_path, raw):
            child = _resolve_mod_file(file_path, mod_name, inline_stack, path_attr)
            if child is None:
                missing_mods.append((file_path, line, mod_name, path_attr))
                continue
            child_mod_path = mod_path + inline_stack + (mod_name,)
            child_is_test = is_cfg_test or owner_if_test is not None
            children[file_path].append((mod_name, child, is_cfg_test, line))
            next_owner = owner_if_test if owner_if_test is not None else (file_path if is_cfg_test else None)
            visit(child, child_mod_path, next_owner)

    if app_mod.is_file():
        visit(app_mod, ("app",), None)
    return {
        "module_files": module_files,
        "file_module": file_module,
        "children": children,
        "test_owner": test_owner,
        "missing_mods": missing_mods,
    }


def _parse_use_tree(body, prefix=(), leading_colons=False):
    """Expand a Rust `use` tree body into `[(segments, alias, is_glob, leading_colons)]`."""
    results = []
    # Split top-level comma-separated entries at brace depth 0.
    entries = []
    depth, start = 0, 0
    for i, ch in enumerate(body):
        if ch == "{":
            depth += 1
        elif ch == "}":
            depth -= 1
        elif ch == "," and depth == 0:
            entries.append(body[start:i])
            start = i + 1
    entries.append(body[start:])

    for entry in entries:
        entry = entry.strip()
        if not entry:
            continue
        entry_leading = leading_colons
        if not prefix and entry.startswith("::"):
            entry_leading = True
            entry = entry[2:].strip()
        brace = entry.find("{")
        if brace >= 0:
            head = entry[:brace].strip()
            if head.endswith("::"):
                head = head[:-2].strip()
            head_segs = tuple(s.strip() for s in head.split("::") if s.strip()) if head else ()
            close = after_closing_brace(entry, brace) - 1
            inner = entry[brace + 1 : close]
            results.extend(_parse_use_tree(inner, prefix + head_segs, entry_leading))
        else:
            alias = None
            m_as = re.search(r"\bas\s+(\w+)\s*$", entry)
            if m_as:
                alias = m_as.group(1)
                entry = entry[: m_as.start()].strip()
            segs = tuple(s.strip() for s in entry.split("::") if s.strip())
            if not segs:
                continue
            if segs[-1] == "*":
                results.append((prefix + segs[:-1], None, True, entry_leading))
            elif segs[-1] == "self":
                full = prefix + segs[:-1]
                if full:
                    results.append((full, alias or full[-1], False, entry_leading))
            else:
                full = prefix + segs
                results.append((full, alias or full[-1], False, entry_leading))
    return results


_USE_STMT = re.compile(r"(?<![\w:])(?P<pub>pub(?:\s*\([^)]*\))?\s+)?use\s+")


def _extract_use_items(code):
    """Yield `(pos, end, is_pub, entries)` for every `use ...;` statement in `code`."""
    n = len(code)
    for m in _USE_STMT.finditer(code):
        # Ensure `use` is at statement/item start (not e.g. `foo.use` or inside a type).
        j = m.start() - 1
        while j >= 0 and code[j].isspace():
            j -= 1
        if j >= 0 and code[j] not in ";{}]":
            continue
        depth = 0
        end = m.end()
        while end < n:
            ch = code[end]
            if ch == "{":
                depth += 1
            elif ch == "}":
                depth -= 1
                if depth < 0:
                    break
            elif ch == ";" and depth == 0:
                break
            end += 1
        if end >= n or code[end] != ";":
            continue
        body = code[m.end() : end]
        entries = _parse_use_tree(body)
        yield m.start(), end + 1, bool(m.group("pub")), entries


def _resolve_segments(
    segs, leading_colons, file_mod_path, inline_stack, module_files, crate_aliases=None
):
    """Resolve a path tuple to `("crate_abs", abs_tuple)` or `("external", crate_name)`."""
    if not segs:
        return None, ()
    if leading_colons:
        return "external", segs
    if crate_aliases and segs[0] in crate_aliases:
        segs = ("crate",) + segs[1:]
    head = segs[0]
    cur = file_mod_path + inline_stack
    if head == "crate":
        return "crate_abs", segs[1:]
    if head == "super":
        k = 0
        while k < len(segs) and segs[k] == "super":
            k += 1
        if k > len(cur):
            return None, ()
        return "crate_abs", cur[: len(cur) - k] + segs[k:]
    if head == "self":
        return "crate_abs", cur + segs[1:]
    if cur + (head,) in module_files:
        return "crate_abs", cur + segs
    return "external", segs


def _is_ancestor_or_same(target_mod, current_mod):
    """Return True if `target_mod` is `current_mod` or one of its ancestor modules."""
    return len(target_mod) <= len(current_mod) and current_mod[: len(target_mod)] == target_mod


def _target_file_for_abs(abs_segs, module_files):
    """Return `(file_path, remaining_item_segs)` for the longest matching module prefix."""
    for length in range(len(abs_segs), 0, -1):
        prefix = abs_segs[:length]
        if prefix in module_files:
            return module_files[prefix], abs_segs[length:]
    return None, abs_segs


def _collect_app_defs_and_reexports(tree):
    """Collect module-level type/trait definitions, `type` aliases, inline modules,
    `use` items, and per-file crate-root aliases in `src/app/`."""
    module_files = tree["module_files"]
    file_module = tree["file_module"]
    # (file_path, inline_stack, name) -> kind ("type" | "trait")
    defs = {}
    # (file_path, inline_stack, name) -> rhs_expr for `type Name = Rhs;`
    type_aliases = {}
    # file_path -> set of inline_stack tuples (non-empty) declared in the file
    inline_mods = defaultdict(set)
    # file_path -> list of (inline_stack, segs, alias, is_glob, leading_colons) for pub use
    pub_uses = defaultdict(list)
    # file_path -> list of (inline_stack, segs, alias, is_glob, leading_colons) for all use
    all_uses = defaultdict(list)
    # file_path -> set of identifiers aliased to the crate root (`use crate as root;`)
    file_crate_aliases = defaultdict(set)

    def_pat = re.compile(r"\b(struct|enum|union|trait)\s+(\w+)\b")
    type_alias_pat = re.compile(r"\btype\s+(\w+)(?:\s*<[^;{]*?>)?\s*=\s*([^;]+);")
    for file_path, mod_path in file_module.items():
        code = read_stripped(file_path)
        code_no_pub_in = _PUB_IN.sub(lambda m: blank(m.group(0)), code)
        events = _scan_inline_modules(code_no_pub_in)
        for _pos, stack, _depth in events:
            if stack:
                inline_mods[file_path].add(stack)
        for m in def_pat.finditer(code_no_pub_in):
            stack, depth = _state_at(events, m.start())
            if depth != len(stack):
                continue
            kind = "trait" if m.group(1) == "trait" else "type"
            name = m.group(2)
            defs[(file_path, stack, name)] = kind
        for m in type_alias_pat.finditer(code_no_pub_in):
            stack, depth = _state_at(events, m.start())
            if depth != len(stack):
                continue
            name = m.group(1)
            rhs = m.group(2).strip()
            type_aliases[(file_path, stack, name)] = rhs
        for pos, _end, is_pub, entries in _extract_use_items(code_no_pub_in):
            stack, depth = _state_at(events, pos)
            for segs, alias, is_glob, leading_colons in entries:
                rec = (stack, segs, alias, is_glob, leading_colons)
                all_uses[file_path].append(rec)
                if is_pub and depth == len(stack):
                    pub_uses[file_path].append(rec)
        # Fixed-point pass for crate-root aliases (`use crate as r1; use r1 as r2;`).
        aliases = set()
        changed = True
        while changed:
            changed = False
            for stack, segs, alias, is_glob, leading_colons in all_uses[file_path]:
                if is_glob or not alias or alias == "crate" or alias in aliases:
                    continue
                kind, resolved = _resolve_segments(
                    segs, leading_colons, mod_path, stack, module_files, aliases
                )
                if kind == "crate_abs" and not resolved:
                    aliases.add(alias)
                    changed = True
        if aliases:
            file_crate_aliases[file_path] = aliases
    return defs, type_aliases, inline_mods, pub_uses, all_uses, file_crate_aliases


def _resolve_item_owner(
    module_file,
    item_name,
    want_kind,
    tree,
    defs,
    type_aliases,
    inline_mods,
    pub_uses,
    all_uses,
    file_crate_aliases,
    inline_stack=(),
    include_private=False,
    seen=None,
):
    """Find the file inside `src/app/` that defines `item_name` (of `want_kind`: 'type' or 'trait'),
    following `type` aliases and re-exports in `(module_file, inline_stack)`."""
    if seen is None:
        seen = set()
    key = (module_file, inline_stack, item_name, want_kind, include_private)
    if key in seen or len(seen) > 24:
        return None
    seen.add(key)
    if defs.get((module_file, inline_stack, item_name)) == want_kind:
        return module_file
    if want_kind == "type" and (module_file, inline_stack, item_name) in type_aliases:
        rhs = type_aliases[(module_file, inline_stack, item_name)]
        for cand_expr, cand_kind in _extract_impl_target_candidates(rhs):
            owner = _resolve_symbol_def(
                module_file,
                inline_stack,
                cand_expr,
                cand_kind,
                tree,
                defs,
                type_aliases,
                inline_mods,
                pub_uses,
                all_uses,
                file_crate_aliases,
                seen=seen,
            )
            if owner is not None:
                return owner
    mod_path = tree["file_module"].get(module_file)
    if mod_path is None:
        return None
    module_files = tree["module_files"]
    crate_aliases = file_crate_aliases.get(module_file)
    uses_list = all_uses.get(module_file, ()) if include_private else pub_uses.get(module_file, ())
    cur_mod = mod_path + inline_stack
    for stack, segs, alias, is_glob, leading_colons in uses_list:
        if stack != inline_stack:
            continue
        if not is_glob and alias != item_name:
            continue
        kind, resolved = _resolve_segments(
            segs, leading_colons, mod_path, inline_stack, module_files, crate_aliases
        )
        if kind != "crate_abs" or not resolved or resolved[0] != "app":
            continue
        target_file, rem = _target_file_for_abs(resolved, module_files)
        if target_file is None:
            continue
        if is_glob:
            next_stack = rem
            next_name = item_name
        else:
            next_stack = rem[:-1] if len(rem) > 1 else ()
            next_name = rem[-1] if rem else segs[-1]
        target_mod = tree["file_module"][target_file] + next_stack
        next_private = bool(is_glob and _is_ancestor_or_same(target_mod, cur_mod))
        owner = _resolve_item_owner(
            target_file,
            next_name,
            want_kind,
            tree,
            defs,
            type_aliases,
            inline_mods,
            pub_uses,
            all_uses,
            file_crate_aliases,
            inline_stack=next_stack,
            include_private=next_private,
            seen=seen,
        )
        if owner is not None:
            return owner
    return None


def _strip_generics(expr):
    """Strip balanced `<...>` generic argument lists from a type/trait path."""
    out, depth = [], 0
    for ch in expr:
        if ch == "<":
            depth += 1
        elif ch == ">":
            depth = max(0, depth - 1)
        elif depth == 0:
            out.append(ch)
    return "".join(out)


def _extract_head_path(type_expr):
    """Extract `(segments_tuple, leading_colons)` from a Rust type or trait expression,
    or `(None, False)` for primitives, tuples, slices, fn pointers, etc."""
    s = type_expr.strip()
    # Strip leading qualifiers like `&`, `&'a`, `&mut`, `*const`, `*mut`, `dyn`.
    while True:
        m = re.match(r"^(?:&(?:'\w+\s+)?(?:mut\s+)?|\*(?:const|mut)\s+|dyn\s+|!\s*)", s)
        if not m:
            break
        s = s[m.end() :].strip()
    if not s or s[0] in "([!":
        return None, False
    if re.match(r"^(?:unsafe\s+|extern\s+|for\s*<|fn\b)", s):
        return None, False
    leading_colons = s.startswith("::")
    if leading_colons:
        s = s[2:].strip()
    no_gen = _strip_generics(s)
    m = re.match(r"^(\w+(?:\s*::\s*\w+)*)", no_gen)
    if not m:
        return None, False
    segs = tuple(part.strip() for part in m.group(1).split("::"))
    if len(segs) == 1 and segs[0] in {
        "bool", "char", "str", "i8", "i16", "i32", "i64", "i128", "isize",
        "u8", "u16", "u32", "u64", "u128", "usize", "f32", "f64",
    }:
        return None, False
    return segs, leading_colons


def _iter_impl_blocks(code):
    """Yield `(pos, trait_expr_or_None, target_expr)` for every `impl ... {` item in `code`."""
    n = len(code)
    for m in re.finditer(r"(?<![\w:])impl\b", code):
        # Distinguish `impl` items from `impl Trait` type expressions.
        j = m.start() - 1
        while j >= 0 and code[j].isspace():
            j -= 1
        if j >= 0:
            if code[j] in ";{}]":
                pass
            elif code[j].isalnum() or code[j] == "_":
                k = j
                while k >= 0 and (code[k].isalnum() or code[k] == "_"):
                    k -= 1
                prev_word = code[k + 1 : j + 1]
                if prev_word not in ("unsafe", "const", "default"):
                    continue
            else:
                continue
        # Scan forward to the opening `{` of the impl block at depth 0 of `<>()[]`.
        i = m.end()
        angle = paren = bracket = 0
        brace_pos = -1
        while i < n:
            ch = code[i]
            if ch == "<":
                angle += 1
            elif ch == ">":
                if i > 0 and code[i - 1] == "-":
                    pass  # `->` arrow, not closing angle bracket
                elif angle > 0:
                    angle -= 1
            elif ch == "(":
                paren += 1
            elif ch == ")":
                paren = max(0, paren - 1)
            elif ch == "[":
                bracket += 1
            elif ch == "]":
                bracket = max(0, bracket - 1)
            elif angle == 0 and paren == 0 and bracket == 0:
                if ch == "{":
                    brace_pos = i
                    break
                if ch == ";":
                    break
            i += 1
        if brace_pos < 0:
            continue
        header = code[m.end() : brace_pos].strip()
        # Strip leading generic parameter list `<...>`.
        if header.startswith("<"):
            depth, idx = 0, 0
            while idx < len(header):
                if header[idx] == "<":
                    depth += 1
                elif header[idx] == ">":
                    depth -= 1
                    if depth == 0:
                        idx += 1
                        break
                idx += 1
            header = header[idx:].strip()
        # Strip optional `const` after `impl<...>`.
        header = re.sub(r"^const\s+", "", header)
        # Find top-level `where` and `for` keywords (at depth 0 of `<>()[]`).
        angle = paren = bracket = 0
        where_pos = None
        for_pos = None
        idx = 0
        hlen = len(header)
        while idx < hlen:
            ch = header[idx]
            if ch == "<":
                angle += 1
            elif ch == ">":
                if idx > 0 and header[idx - 1] == "-":
                    pass
                elif angle > 0:
                    angle -= 1
            elif ch == "(":
                paren += 1
            elif ch == ")":
                paren = max(0, paren - 1)
            elif ch == "[":
                bracket += 1
            elif ch == "]":
                bracket = max(0, bracket - 1)
            elif angle == 0 and paren == 0 and bracket == 0:
                if header.startswith("where", idx) and (
                    idx == 0 or not (header[idx - 1].isalnum() or header[idx - 1] == "_")
                ) and (
                    idx + 5 == hlen or not (header[idx + 5].isalnum() or header[idx + 5] == "_")
                ):
                    where_pos = idx
                    break
                if for_pos is None and header.startswith("for", idx) and (
                    idx == 0 or not (header[idx - 1].isalnum() or header[idx - 1] == "_")
                ) and (
                    idx + 3 == hlen or not (header[idx + 3].isalnum() or header[idx + 3] == "_")
                ):
                    for_pos = idx
            idx += 1
        if where_pos is not None:
            header = header[:where_pos].strip()
        if for_pos is not None and (where_pos is None or for_pos < where_pos):
            trait_part = header[:for_pos].strip()
            target_part = header[for_pos + 3 :].strip()
        else:
            trait_part = None
            target_part = header
        yield m.start(), trait_part, target_part


def _split_first_generic_arg(expr):
    """If `expr` ends with balanced `<...>`, return the first top-level generic argument."""
    start = expr.find("<")
    if start < 0:
        return None
    depth = 0
    arg_chars = []
    for ch in expr[start + 1 :]:
        if ch in "<([":
            depth += 1
            arg_chars.append(ch)
        elif ch in ">)]":
            if ch == ">" and depth == 0:
                return "".join(arg_chars).strip()
            depth = max(0, depth - 1)
            arg_chars.append(ch)
        elif ch == "," and depth == 0:
            return "".join(arg_chars).strip()
        else:
            arg_chars.append(ch)
    return None


def _extract_impl_target_candidates(expr):
    """Yield `(sub_expr, want_kind)` candidates for an `impl` target type, unwrapping
    references, `dyn Trait`, and Rust fundamental wrapper types (`Box<T>`, `Pin<T>`)."""
    s = expr.strip()
    while s.startswith("(") and s.endswith(")"):
        s = s[1:-1].strip()
    # Strip leading references / raw pointers.
    while True:
        m = re.match(r"^(?:&(?:'\w+\s+)?(?:mut\s+)?|\*(?:const|mut)\s+)", s)
        if not m:
            break
        s = s[m.end() :].strip()
        while s.startswith("(") and s.endswith(")"):
            s = s[1:-1].strip()
    if not s:
        return
    if re.match(r"^dyn\s+", s):
        rest = re.sub(r"^dyn\s+", "", s, count=1).strip()
        # Take the principal trait path before any top-level `+` bound.
        depth = 0
        end = len(rest)
        for i, ch in enumerate(rest):
            if ch in "<([":
                depth += 1
            elif ch in ">)]":
                depth = max(0, depth - 1)
            elif ch == "+" and depth == 0:
                end = i
                break
        trait_head = rest[:end].strip()
        if trait_head:
            yield trait_head, "trait"
        return
    yield s, "type"
    # Unwrap Rust fundamental types (`Box<T>`, `Pin<T>`), which orphan rules look through.
    segs, _ = _extract_head_path(s)
    if segs in {
        ("Box",),
        ("std", "boxed", "Box"),
        ("alloc", "boxed", "Box"),
        ("Pin",),
        ("std", "pin", "Pin"),
        ("core", "pin", "Pin"),
    }:
        inner = _split_first_generic_arg(s)
        if inner:
            yield from _extract_impl_target_candidates(inner)


def _resolve_symbol_def(
    file_path,
    inline_stack,
    expr,
    want_kind,
    tree,
    defs,
    type_aliases,
    inline_mods,
    pub_uses,
    all_uses,
    file_crate_aliases,
    seen=None,
):
    """Resolve a type/trait expression in `file_path` to its defining file inside `src/app/`, or None."""
    if seen is None:
        seen = set()
    segs, leading_colons = _extract_head_path(expr)
    if not segs:
        return None
    mod_path = tree["file_module"][file_path]
    module_files = tree["module_files"]
    crate_aliases = file_crate_aliases.get(file_path)
    cur_mod = mod_path + inline_stack
    if len(segs) == 1 and not leading_colons:
        name = segs[0]
        # Defined directly in this file (at current inline stack or file top level)?
        if defs.get((file_path, inline_stack, name)) == want_kind:
            return file_path
        if defs.get((file_path, (), name)) == want_kind:
            return file_path
        # Local `type Alias = ...;` in this file?
        if want_kind == "type":
            for alias_stack in (inline_stack, ()):
                alias_key = ("alias", file_path, alias_stack, name)
                if (file_path, alias_stack, name) in type_aliases and alias_key not in seen:
                    seen.add(alias_key)
                    rhs = type_aliases[(file_path, alias_stack, name)]
                    for cand_expr, cand_kind in _extract_impl_target_candidates(rhs):
                        owner = _resolve_symbol_def(
                            file_path,
                            alias_stack,
                            cand_expr,
                            cand_kind,
                            tree,
                            defs,
                            type_aliases,
                            inline_mods,
                            pub_uses,
                            all_uses,
                            file_crate_aliases,
                            seen=seen,
                        )
                        if owner is not None:
                            return owner
        # Imported via `use` in this file (exact alias first, then glob)?
        for pass_glob in (False, True):
            for u_stack, u_segs, alias, is_glob, u_leading in all_uses.get(file_path, ()):
                if is_glob != pass_glob:
                    continue
                if u_stack and not (
                    len(inline_stack) >= len(u_stack) and inline_stack[: len(u_stack)] == u_stack
                ):
                    continue
                if not is_glob and alias != name:
                    continue
                kind, resolved = _resolve_segments(
                    u_segs, u_leading, mod_path, u_stack, module_files, crate_aliases
                )
                if kind != "crate_abs" or not resolved or resolved[0] != "app":
                    continue
                target_file, rem = _target_file_for_abs(resolved, module_files)
                if target_file is None:
                    continue
                if is_glob:
                    next_stack = rem
                    lookup = name
                else:
                    next_stack = rem[:-1] if len(rem) > 1 else ()
                    lookup = rem[-1] if rem else u_segs[-1]
                target_mod = tree["file_module"][target_file] + next_stack
                include_private = bool(is_glob and _is_ancestor_or_same(target_mod, cur_mod))
                owner = _resolve_item_owner(
                    target_file,
                    lookup,
                    want_kind,
                    tree,
                    defs,
                    type_aliases,
                    inline_mods,
                    pub_uses,
                    all_uses,
                    file_crate_aliases,
                    inline_stack=next_stack,
                    include_private=include_private,
                    seen=seen,
                )
                if owner is not None:
                    return owner
        return None
    # Multi-segment path: resolve head via crate alias, inline module, `use` alias, glob, or module path.
    kind, resolved = _resolve_segments(
        segs, leading_colons, mod_path, inline_stack, module_files, crate_aliases
    )
    if kind == "external" and not leading_colons:
        head = segs[0]
        # 0. Inline module declared in this file (`mod inner { ... } impl inner::A {}`).
        if inline_stack + (head,) in inline_mods.get(file_path, ()):
            resolved = mod_path + inline_stack + segs
            kind = "crate_abs"
        elif inline_stack and (head,) in inline_mods.get(file_path, ()):
            resolved = mod_path + segs
            kind = "crate_abs"
        # 1. Exact `use ... as head;` alias in this file.
        if kind != "crate_abs":
            for u_stack, u_segs, alias, is_glob, u_leading in all_uses.get(file_path, ()):
                if is_glob or alias != head:
                    continue
                if u_stack and not (
                    len(inline_stack) >= len(u_stack) and inline_stack[: len(u_stack)] == u_stack
                ):
                    continue
                ukind, uresolved = _resolve_segments(
                    u_segs, u_leading, mod_path, u_stack, module_files, crate_aliases
                )
                if ukind == "crate_abs":
                    if not uresolved:
                        resolved = segs[1:]
                        kind = "crate_abs"
                        break
                    if uresolved[0] == "app":
                        resolved = uresolved + segs[1:]
                        kind = "crate_abs"
                        break
        # 2. Glob import (e.g., `use super::*;` or `use crate::app::*;` exposing child `mod core;` or a `use` alias).
        if kind != "crate_abs":
            for u_stack, u_segs, _alias, is_glob, u_leading in all_uses.get(file_path, ()):
                if not is_glob:
                    continue
                if u_stack and not (
                    len(inline_stack) >= len(u_stack) and inline_stack[: len(u_stack)] == u_stack
                ):
                    continue
                ukind, uresolved = _resolve_segments(
                    u_segs, u_leading, mod_path, u_stack, module_files, crate_aliases
                )
                if ukind != "crate_abs" or not uresolved or uresolved[0] != "app":
                    continue
                gfile, grem = _target_file_for_abs(uresolved, module_files)
                if gfile is None:
                    continue
                gmod = tree["file_module"][gfile]
                target_mod = gmod + grem
                if target_mod + (head,) in module_files or grem + (head,) in inline_mods.get(gfile, ()):
                    resolved = target_mod + segs
                    kind = "crate_abs"
                    break
                include_private = _is_ancestor_or_same(target_mod, cur_mod)
                g_uses = all_uses.get(gfile, ()) if include_private else pub_uses.get(gfile, ())
                g_crate_aliases = file_crate_aliases.get(gfile)
                for gu_stack, gu_segs, gu_alias, gu_glob, gu_leading in g_uses:
                    if gu_stack != grem or gu_glob or gu_alias != head:
                        continue
                    gukind, guresolved = _resolve_segments(
                        gu_segs, gu_leading, gmod, grem, module_files, g_crate_aliases
                    )
                    if gukind == "crate_abs":
                        if not guresolved:
                            resolved = segs[1:]
                            kind = "crate_abs"
                            break
                        if guresolved[0] == "app":
                            resolved = guresolved + segs[1:]
                            kind = "crate_abs"
                            break
                if kind == "crate_abs":
                    break
    if kind != "crate_abs" or not resolved or resolved[0] != "app":
        return None
    target_file, rem = _target_file_for_abs(resolved, module_files)
    if target_file is None or not rem:
        return None
    next_stack = rem[:-1] if len(rem) > 1 else ()
    return _resolve_item_owner(
        target_file,
        rem[-1],
        want_kind,
        tree,
        defs,
        type_aliases,
        inline_mods,
        pub_uses,
        all_uses,
        file_crate_aliases,
        inline_stack=next_stack,
        seen=seen,
    )


def _resolve_impl_target_def(
    file_path,
    inline_stack,
    target_expr,
    tree,
    defs,
    type_aliases,
    inline_mods,
    pub_uses,
    all_uses,
    file_crate_aliases,
):
    """Resolve an `impl` target expression (including `dyn Trait` and `Box`/`Pin` wrappers)
    to its defining file inside `src/app/`, or None."""
    for cand_expr, cand_kind in _extract_impl_target_candidates(target_expr):
        owner = _resolve_symbol_def(
            file_path,
            inline_stack,
            cand_expr,
            cand_kind,
            tree,
            defs,
            type_aliases,
            inline_mods,
            pub_uses,
            all_uses,
            file_crate_aliases,
        )
        if owner is not None:
            return owner
    return None


def read_app_core(list_path=APP_CORE, root=ROOT):
    """Read listed `src/app/.../*.rs` paths from `list_path`."""
    entries = []
    if not list_path.is_file():
        return entries
    for line in list_path.read_text(encoding="utf-8").splitlines():
        entry = line.split("#")[0].strip()
        if entry:
            entries.append(entry)
    return entries


_INLINE_CRATE_PATH = re.compile(r"(?<![\w:$])crate(?:\s*::\s*\w+)+")
_INLINE_SUPER_PATH = re.compile(r"(?<![\w:$])(?:super\s*::\s*)+(?:\w+(?:\s*::\s*\w+)*)")
_INLINE_SELF_PATH = re.compile(r"(?<![\w:$])self(?:\s*::\s*\w+)+")
_FORBIDDEN_INLINE = re.compile(
    r"(?<![\w.:$])(?:::\s*)?(" + "|".join(sorted(FORBIDDEN_APP_CORE_CRATES)) + r")\s*::"
)
_FORBIDDEN_EXTERN = re.compile(
    r"\bextern\s+crate\s+(" + "|".join(sorted(FORBIDDEN_APP_CORE_CRATES)) + r")\b"
)
_FORBIDDEN_CATALOG_FREE_INLINE = re.compile(
    r"(?<![\w.:$])(?:::\s*)?(" + "|".join(sorted(FORBIDDEN_CATALOG_FREE_CRATES)) + r")\s*::"
)
_FORBIDDEN_CATALOG_FREE_EXTERN = re.compile(
    r"\bextern\s+crate\s+(" + "|".join(sorted(FORBIDDEN_CATALOG_FREE_CRATES)) + r")\b"
)


def check_app_core(root=ROOT, src=SRC, list_path=APP_CORE, report_errors=True):
    """Enforce the bidirectional closure ratchet inside `src/app/` (production + all
    `#[cfg(test)]` items including out-of-line test files resolved through `#[path]`).

    Returns `(errors, listed_count)`.
    """
    errors = []
    def rel(p):
        try:
            return p.relative_to(root).as_posix()
        except ValueError:
            return p.as_posix()

    if not list_path.is_file():
        errors.append(f"{rel(list_path)} is missing")
        if report_errors:
            for err in errors:
                print(err)
        return errors, 0

    raw_entries = read_app_core(list_path, root)
    tree = build_app_tree(root, src)
    module_files = tree["module_files"]
    file_module = tree["file_module"]
    children = tree["children"]
    test_owner = tree["test_owner"]
    for decl_path, line, mod_name, path_attr in tree["missing_mods"]:
        via = f' (path="{path_attr}")' if path_attr else ""
        errors.append(f"{rel(decl_path)}:{line}: could not resolve `mod {mod_name};`{via}")

    listed = set()
    seen = set()
    for entry in raw_entries:
        if entry in seen:
            errors.append(f"{rel(list_path)}: duplicate entry {entry}")
            continue
        seen.add(entry)
        p = (root / entry).resolve()
        if not entry.startswith("src/app/") or not entry.endswith(".rs"):
            errors.append(f"{rel(list_path)}: {entry} must be a .rs file under src/app/")
            continue
        if not p.is_file():
            errors.append(f"{rel(list_path)}: {entry} does not exist")
            continue
        if p in test_owner:
            errors.append(
                f"{rel(list_path)}: {entry} is a #[cfg(test)] file of {rel(test_owner[p])}; "
                "list the declaring file instead"
            )
            continue
        if p not in file_module:
            errors.append(f"{rel(list_path)}: {entry} is not reachable from src/app/mod.rs")
            continue
        listed.add(p)

    if not listed:
        if report_errors:
            for err in errors:
                print(err)
        return errors, 0

    # All files governed as listed: listed files plus every out-of-line test file
    # attributed to a listed file.
    def effective_owner(p):
        return test_owner.get(p, p)

    defs, type_aliases, inline_mods, pub_uses, all_uses, file_crate_aliases = (
        _collect_app_defs_and_reexports(tree)
    )

    # 1. Check every listed file and every out-of-line test file attributed to it.
    governed = [p for p in sorted(file_module) if effective_owner(p) in listed]
    for file_path in governed:
        owner = effective_owner(file_path)
        owner_tag = "" if file_path == owner else f" (test of {rel(owner)})"
        mod_path = file_module[file_path]
        crate_root_aliases = file_crate_aliases.get(file_path, set())
        # Submodules declared by a listed file: non-test submodules must also be listed.
        for _name, child_path, is_cfg_test, line in children.get(file_path, ()):
            if not is_cfg_test and effective_owner(child_path) not in listed:
                errors.append(
                    f"{rel(file_path)}:{line}{owner_tag}: listed file declares unlisted submodule {rel(child_path)}"
                )
        raw_code = read_stripped(file_path)
        code = _PUB_IN.sub(lambda m: blank(m.group(0)), raw_code)
        events = _scan_inline_modules(code)

        # Scan all `use` statements (production AND `#[cfg(test)]`), resolving any
        # crate-root aliases (`use crate as root; use root::...;`) collected above.
        use_spans = []
        for pos, end, _is_pub, entries in _extract_use_items(code):
            use_spans.append((pos, end))
            stack, _depth = _state_at(events, pos)
            line = code.count("\n", 0, pos) + 1
            for segs, _alias, _is_glob, leading_colons in entries:
                kind, resolved = _resolve_segments(
                    segs, leading_colons, mod_path, stack, module_files, crate_root_aliases
                )
                if kind == "external":
                    if resolved and resolved[0] in FORBIDDEN_APP_CORE_CRATES:
                        errors.append(
                            f"{rel(file_path)}:{line}{owner_tag}: listed file must not use GUI crate `{resolved[0]}`"
                        )
                elif kind == "crate_abs" and resolved:
                    if resolved[0] in FORBIDDEN_APP_CORE_MODULES:
                        errors.append(
                            f"{rel(file_path)}:{line}{owner_tag}: listed file must not use `{resolved[0]}`"
                        )
                    elif resolved[0] == "app":
                        target_file, _rem = _target_file_for_abs(resolved, module_files)
                        if target_file is not None and effective_owner(target_file) not in listed:
                            errors.append(
                                f"{rel(file_path)}:{line}{owner_tag}: listed file imports unlisted {rel(target_file)}"
                            )

        # Blank `use` statements before scanning inline paths so nothing is double-reported.
        inline_code = _blank_spans(code, use_spans)

        # Forbidden GUI crates via inline paths or `extern crate`.
        for m in _FORBIDDEN_INLINE.finditer(inline_code):
            line = inline_code.count("\n", 0, m.start()) + 1
            errors.append(
                f"{rel(file_path)}:{line}{owner_tag}: listed file must not reach GUI crate `{m.group(1)}`"
            )
        for m in _FORBIDDEN_EXTERN.finditer(inline_code):
            line = inline_code.count("\n", 0, m.start()) + 1
            errors.append(
                f"{rel(file_path)}:{line}{owner_tag}: listed file must not reach GUI crate `{m.group(1)}`"
            )

        # Inline `crate::...`, `super::...`, `self::...`, and `<crate_alias>::...` paths.
        inline_pats = [_INLINE_CRATE_PATH, _INLINE_SUPER_PATH, _INLINE_SELF_PATH]
        if crate_root_aliases:
            alias_pat = re.compile(
                r"(?<![\w:$])(?:"
                + "|".join(re.escape(a) for a in sorted(crate_root_aliases))
                + r")(?:\s*::\s*\w+)+"
            )
            inline_pats.append(alias_pat)
        for pat in inline_pats:
            for m in pat.finditer(inline_code):
                segs = tuple(part.strip() for part in m.group(0).split("::"))
                stack, _depth = _state_at(events, m.start())
                kind, resolved = _resolve_segments(
                    segs, False, mod_path, stack, module_files, crate_root_aliases
                )
                if kind != "crate_abs" or not resolved:
                    continue
                line = inline_code.count("\n", 0, m.start()) + 1
                if resolved[0] in FORBIDDEN_APP_CORE_MODULES:
                    errors.append(
                        f"{rel(file_path)}:{line}{owner_tag}: listed file must not reach `{resolved[0]}`"
                    )
                elif resolved[0] == "app":
                    target_file, _rem = _target_file_for_abs(resolved, module_files)
                    if target_file is not None and effective_owner(target_file) not in listed:
                        errors.append(
                            f"{rel(file_path)}:{line}{owner_tag}: listed file references unlisted {rel(target_file)}"
                        )

    # 2. Bidirectional `impl` check across ALL files in `src/app/` (production + tests).
    for file_path in sorted(file_module):
        owner = effective_owner(file_path)
        in_listed = owner in listed
        owner_tag = "" if file_path == owner else f" (test of {rel(owner)})"
        code = _PUB_IN.sub(lambda m: blank(m.group(0)), read_stripped(file_path))
        events = _scan_inline_modules(code)
        for pos, trait_expr, target_expr in _iter_impl_blocks(code):
            stack, _depth = _state_at(events, pos)
            line = code.count("\n", 0, pos) + 1
            target_def = _resolve_impl_target_def(
                file_path,
                stack,
                target_expr,
                tree,
                defs,
                type_aliases,
                inline_mods,
                pub_uses,
                all_uses,
                file_crate_aliases,
            )
            trait_def = (
                _resolve_symbol_def(
                    file_path,
                    stack,
                    trait_expr,
                    "trait",
                    tree,
                    defs,
                    type_aliases,
                    inline_mods,
                    pub_uses,
                    all_uses,
                    file_crate_aliases,
                )
                if trait_expr is not None
                else None
            )
            if in_listed:
                if target_def is not None and effective_owner(target_def) not in listed:
                    errors.append(
                        f"{rel(file_path)}:{line}{owner_tag}: listed file must not `impl` unlisted type from {rel(target_def)}"
                    )
                if trait_def is not None and effective_owner(trait_def) not in listed:
                    errors.append(
                        f"{rel(file_path)}:{line}{owner_tag}: listed file must not `impl` unlisted trait from {rel(trait_def)}"
                    )
                if trait_expr is None and target_def is None:
                    segs, _ = _extract_head_path(target_expr)
                    if segs is not None:
                        errors.append(
                            f"{rel(file_path)}:{line}{owner_tag}: listed file has inherent `impl` for type `{target_expr}` not defined in a listed file"
                        )
            else:
                # Unlisted file: must not `impl` a type defined in a listed file
                # (except `impl UnlistedTrait for ListedType`, which Rust's orphan rule allows).
                if target_def is not None and effective_owner(target_def) in listed:
                    if trait_expr is None:
                        errors.append(
                            f"{rel(file_path)}:{line}{owner_tag}: unlisted file must not `impl` listed type `{target_expr}` (defined in {rel(target_def)})"
                        )
                    elif trait_def is None or effective_owner(trait_def) in listed:
                        errors.append(
                            f"{rel(file_path)}:{line}{owner_tag}: unlisted file must not `impl {trait_expr} for {target_expr}` (orphan-rule E0116; type defined in {rel(target_def)})"
                        )

    if report_errors:
        for err in errors:
            print(err)
    return errors, len(listed)


def check_window_free_modules(root=ROOT, src=SRC, report_errors=True):
    """Ensure production code in `WINDOW_FREE_MODULES` never reaches GUI crates,
    and production code in `CATALOG_FREE_MODULES` never reaches catalog/editing crates."""
    errors = []
    test_paths = test_module_files() if src == SRC else set()
    catalog_free = frozenset(CATALOG_FREE_MODULES)
    for module in WINDOW_FREE_MODULES:
        mod_file = src / f"{module}.rs"
        mod_dir = src / module
        files = []
        if mod_file.is_file():
            files.append(mod_file)
        if mod_dir.is_dir():
            files.extend(sorted(mod_dir.rglob("*.rs")))
        check_catalog = module in catalog_free
        for path in files:
            if is_test_file(path, test_paths):
                continue
            code = read_stripped(path)
            excluded = test_spans(code)
            rel = path.relative_to(root).as_posix()
            use_spans = []
            for pos, end, _is_pub, entries in _extract_use_items(code):
                use_spans.append((pos, end))
                if any(start <= pos < end for start, end in excluded):
                    continue
                line = code.count("\n", 0, pos) + 1
                for segs, _alias, _is_glob, _leading in entries:
                    if segs and segs[0] in FORBIDDEN_APP_CORE_CRATES:
                        errors.append(
                            f"{rel}:{line}: window-free module `{module}` must not use GUI crate `{segs[0]}`"
                        )
                    if check_catalog and segs and segs[0] in FORBIDDEN_CATALOG_FREE_CRATES:
                        errors.append(
                            f"{rel}:{line}: catalog-free module `{module}` must not use crate `{segs[0]}`"
                        )
            non_use = list(code)
            for a, b in use_spans:
                non_use[a:b] = blank(code[a:b])
            inline_code = "".join(non_use)
            for pat in (_FORBIDDEN_INLINE, _FORBIDDEN_EXTERN):
                for m in pat.finditer(inline_code):
                    if any(start <= m.start() < end for start, end in excluded):
                        continue
                    line = inline_code.count("\n", 0, m.start()) + 1
                    errors.append(
                        f"{rel}:{line}: window-free module `{module}` must not reach GUI crate `{m.group(1)}`"
                    )
            if check_catalog:
                for pat in (_FORBIDDEN_CATALOG_FREE_INLINE, _FORBIDDEN_CATALOG_FREE_EXTERN):
                    for m in pat.finditer(inline_code):
                        if any(start <= m.start() < end for start, end in excluded):
                            continue
                        line = inline_code.count("\n", 0, m.start()) + 1
                        errors.append(
                            f"{rel}:{line}: catalog-free module `{module}` must not reach crate `{m.group(1)}`"
                        )
    if report_errors:
        for err in errors:
            print(err)
    return errors


_APP_CRATE_FAST_TOKENS = tuple(
    sorted(FORBIDDEN_APP_CORE_CRATES | {"rawmakase_core", "rawmakase_cli", "window_platform"})
)


def check_app_crate(root=ROOT, report_errors=True):
    """Ensure every file in `crates/rawmakase-app/src/` (production AND `#[cfg(test)]`)
    never references GUI/windowing crates (`FORBIDDEN_APP_CORE_CRATES`) or
    `window_platform`, and that `session.rs` stays free of catalog/editing crates."""
    app_src = root / "crates" / "rawmakase-app" / "src"
    if not app_src.is_dir():
        return []
    errors = []
    for path in sorted(app_src.rglob("*.rs")):
        raw = read_raw(path)
        if not any(tok in raw for tok in _APP_CRATE_FAST_TOKENS):
            continue
        code = read_stripped(path)
        rel = path.relative_to(root).as_posix()
        use_spans = []
        for pos, end, _is_pub, entries in _extract_use_items(code):
            use_spans.append((pos, end))
            line = code.count("\n", 0, pos) + 1
            for segs, _alias, _is_glob, _leading in entries:
                if segs and segs[0] in FORBIDDEN_APP_CORE_CRATES:
                    errors.append(
                        f"{rel}:{line}: rawmakase-app must not use GUI crate `{segs[0]}`"
                    )
                if segs and segs[0] == "rawmakase_core":
                    errors.append(
                        f"{rel}:{line}: rawmakase-app must not use embedding library `rawmakase_core`"
                    )
                if len(segs) >= 2 and segs[0] == "rawmakase_cli" and segs[1] in ("render_command", "commands"):
                    errors.append(
                        f"{rel}:{line}: rawmakase-app must not use `rawmakase_cli::{segs[1]}`"
                    )
                if "window_platform" in segs:
                    errors.append(
                        f"{rel}:{line}: rawmakase-app must not reference `window_platform`"
                    )
        inline_code = _blank_spans(code, use_spans)
        for pat in (_FORBIDDEN_INLINE, _FORBIDDEN_EXTERN):
            for m in pat.finditer(inline_code):
                line = inline_code.count("\n", 0, m.start()) + 1
                errors.append(
                    f"{rel}:{line}: rawmakase-app must not reach GUI crate `{m.group(1)}`"
                )
        for m in re.finditer(r"\brawmakase_core\b|\brawmakase_cli\s*::\s*(?:render_command|commands)\b", inline_code):
            line = inline_code.count("\n", 0, m.start()) + 1
            errors.append(
                f"{rel}:{line}: rawmakase-app must not reach `{m.group(0)}`"
            )
        for m in re.finditer(r"\bwindow_platform\b", inline_code):
            line = inline_code.count("\n", 0, m.start()) + 1
            errors.append(
                f"{rel}:{line}: rawmakase-app must not reference `window_platform`"
            )
    # `session.rs` production code stays free of catalog/editing crates.
    session_rs = app_src / "session.rs"
    if session_rs.is_file():
        code = read_stripped(session_rs)
        excluded = test_spans(code)
        rel = session_rs.relative_to(root).as_posix()
        for pat in (_FORBIDDEN_CATALOG_FREE_INLINE, _FORBIDDEN_CATALOG_FREE_EXTERN):
            for m in pat.finditer(code):
                if any(start <= m.start() < end for start, end in excluded):
                    continue
                line = code.count("\n", 0, m.start()) + 1
                errors.append(
                    f"{rel}:{line}: rawmakase-app::session must not reach crate `{m.group(1)}`"
                )
    # Enforce top-level module layering, cycles, and closures inside `crates/rawmakase-app/src/`.
    app_allowed = root / "scripts" / "deps-app-allowed.txt"
    app_closures = root / "scripts" / "deps-app-closures.txt"
    if (app_src / "lib.rs").is_file():
        if not app_allowed.is_file():
            errors.append(
                f"rawmakase-app: missing layering rule file {app_allowed.relative_to(root)}"
            )
        if not app_closures.is_file():
            errors.append(
                f"rawmakase-app: missing closure rule file {app_closures.relative_to(root)}"
            )
        if app_allowed.is_file() and app_closures.is_file():
            app_modules = set(top_level_modules(app_src))
            app_edges_with_crates = production_edges(with_crates=True, src_dir=app_src, root=root)
            app_edges = {k: v for k, v in app_edges_with_crates.items() if k[1] in app_modules}
            allowed = read_allowed(app_allowed)
            for edge in sorted(set(app_edges) - allowed):
                sites = ", ".join(app_edges[edge][:3])
                errors.append(
                    f"rawmakase-app: new dependency {edge_line(edge)} ({sites}); not in {app_allowed.relative_to(root)}"
                )
            for edge in sorted(allowed - set(app_edges)):
                errors.append(
                    f"rawmakase-app: {edge_line(edge)} is no longer used: delete it from {app_allowed.relative_to(root)}"
                )
            for component in cycles(app_edges):
                errors.append("rawmakase-app: cycle between " + ", ".join(component))
            known = app_modules | set(crate_modules(app_src))
            for module, forbidden in read_closures(app_closures):
                for name in [module, *forbidden]:
                    if name not in known:
                        errors.append(
                            f"{app_closures.relative_to(root)} names {name}, which is no top-level module in rawmakase-app"
                        )
                reached = reaches(app_edges_with_crates, module)
                for other in forbidden:
                    if other in reached:
                        errors.append(
                            f"rawmakase-app: {module} must not reach {other}, but does: {path_to(app_edges_with_crates, module, other)}"
                        )
    if report_errors:
        for err in errors:
            print(err)
    return errors


def check(edges, edges_with_crates=None):
    allowed = read_allowed()
    new = sorted(set(edges) - allowed)
    stale = sorted(allowed - set(edges))
    for edge in new:
        print(f"New dependency {edge_line(edge)}, used at:")
        for site in edges[edge]:
            print(f"    {site}")
    for edge in stale:
        print(f"{edge_line(edge)} is no longer used: delete it from {ALLOWED.relative_to(ROOT)}")
    if new:
        print(
            "\nA new edge between top-level modules needs a reason. If it fits the layering in\n"
            "docs/architecture.md, add it to the allow-list in the same pull request."
        )
    found = cycles(edges)
    for component in found:
        print("Cycle between " + ", ".join(component))
    if edges_with_crates is None:
        edges_with_crates = production_edges(with_crates=True)
    broken = check_closures(edges_with_crates)
    broken_crates, crate_rules = check_crates()
    broken += broken_crates
    app_core_errors, app_core_count = check_app_core()
    broken += len(app_core_errors)
    broken += len(check_window_free_modules())
    broken += len(check_app_crate())
    if "deps" not in sys.modules:
        sys.modules["deps"] = sys.modules[__name__]
    import ambient  # Imports this module, so it is loaded only here.

    broken += ambient.check()
    if not new and not stale and not found and not broken:
        rules = len(read_closures())
        print(
            f"{len(edges)} module dependencies, all allowed; no cycles; {rules} closure rules,"
            f" {crate_rules} crate rules and {app_core_count} app-core files hold."
        )
    return 1 if new or stale or found or broken else 0


def report(edges):
    for edge in sorted(edges):
        print(f"{edge_line(edge)} ({len(edges[edge])})")
        for site in edges[edge]:
            print(f"    {site}")
    found = cycles(edges)
    print(f"\n{len(found)} cycle(s)")
    for component in found:
        print("    " + ", ".join(component))
    return 0


def write(edges):
    header = (
        "# Allowed dependencies between top-level modules, checked by scripts/deps.py.\n"
        "# Delete a line when the code stops needing it. A new line needs a reason that\n"
        "# fits the layering in docs/architecture.md.\n"
    )
    ALLOWED.write_text(header + "".join(edge_line(e) + "\n" for e in sorted(edges)), encoding="utf-8")
    print(f"Wrote {len(edges)} edges to {ALLOWED.relative_to(ROOT)}")
    return 0


COMMANDS = {"check": check, "report": report, "write": write}

if __name__ == "__main__":
    if len(sys.argv) != 2 or sys.argv[1] not in COMMANDS:
        sys.exit(f"usage: {sys.argv[0]} {{{'|'.join(COMMANDS)}}}")
    if sys.argv[1] == "check":
        modules = set(top_level_modules())
        edges_with_crates = production_edges(with_crates=True)
        edges = {k: v for k, v in edges_with_crates.items() if k[1] in modules}
        sys.exit(check(edges, edges_with_crates))
    sys.exit(COMMANDS[sys.argv[1]](production_edges()))
