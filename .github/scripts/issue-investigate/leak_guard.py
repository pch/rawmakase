"""Defense-in-depth leak scanner and URL validator for automated issue replies."""

from __future__ import annotations

import base64
import posixpath
import re
import urllib.parse

LEAK_PATTERNS: list[tuple[str, re.Pattern[str]]] = [
    ("runner or local home path (/home/)", re.compile(r"/home/[A-Za-z0-9._-]+")),
    ("local home path (/Users/)", re.compile(r"/Users/[A-Za-z0-9._-]+")),
    ("runner temp or workspace path", re.compile(r"/runner/work/|/home/runner/")),
    ("private key filename", re.compile(r"private-key\.pem|TRIAGE_APP_PRIVATE_KEY|OPENAI_API_KEY")),
    ("SSH private key path", re.compile(r"\.ssh/id_[A-Za-z0-9_-]+")),
    ("PEM private key block", re.compile(r"BEGIN [A-Z0-9 ]*PRIVATE KEY")),
    ("GitHub classic or app token", re.compile(r"\bgh[sopur]_[A-Za-z0-9_]{20,}\b")),
    ("GitHub fine-grained PAT", re.compile(r"\bgithub_pat_[A-Za-z0-9_]{20,}\b")),
    ("Anthropic API key", re.compile(r"\bsk-ant-[A-Za-z0-9_-]{16,}\b")),
    ("OpenAI or OpenRouter API key", re.compile(r"\bsk-(?:proj-|or-v1-)?[A-Za-z0-9_-]{20,}\b")),
    ("Google API key", re.compile(r"\bAIza[0-9A-Za-z_-]{30,}\b")),
    ("AWS access key", re.compile(r"\bAKIA[0-9A-Z]{16}\b")),
    ("Actions runtime bearer token", re.compile(r"\beyJ[A-Za-z0-9_-]{20,}\.[A-Za-z0-9_-]{20,}\.[A-Za-z0-9_-]{20,}\b")),
]

# Detect trivially base64-encoded secret prefixes at all 3 byte alignments
# (offset 0, 1, or 2 bytes into a 3-byte base64 group). For each raw prefix:
# - offset 0: full 3-byte-aligned blocks encode cleanly from char 0.
# - offset 1: prepending 1 byte makes chars [2 : 2 + 4*k] depend solely on raw[0:].
# - offset 2: prepending 2 bytes makes chars [3 : 3 + 4*k] depend solely on raw[0:].
_B64_SENSITIVE_PREFIXES: tuple[tuple[str, str], ...] = (
    ("base64 PEM header", "-----BEGIN "),
    ("base64 /home/ path", "/home/runner"),
    ("base64 /Users/ path", "/Users/"),
    ("base64 GitHub PAT", "github_pat_"),
    ("base64 Anthropic key", "sk-ant-"),
    ("base64 OpenAI proj key", "sk-proj-"),
)


def _alignment_needles(raw_bytes: bytes) -> list[str]:
    """Return invariant base64 substrings for offsets 0, 1, and 2 (each >= 6 chars)."""
    needles: list[str] = []
    # Offset 0: complete 3-byte groups from start.
    n0 = (len(raw_bytes) // 3) * 3
    if n0 >= 6:
        needles.append(base64.b64encode(raw_bytes[:n0]).decode("ascii"))
    # Offset 1: 1 leading byte -> chars [2 : ((1 + len) // 3) * 4] depend only on raw_bytes.
    n1_groups = (1 + len(raw_bytes)) // 3
    if n1_groups >= 2:
        enc1 = base64.b64encode(b"\x00" + raw_bytes[: n1_groups * 3 - 1]).decode("ascii")
        # Verify invariant substring against 0xFF padding byte too.
        enc1_alt = base64.b64encode(b"\xff" + raw_bytes[: n1_groups * 3 - 1]).decode("ascii")
        sub1 = enc1[2:]
        if len(sub1) >= 6 and sub1 == enc1_alt[2:]:
            needles.append(sub1)
    # Offset 2: 2 leading bytes -> chars [3 : ((2 + len) // 3) * 4] depend only on raw_bytes.
    n2_groups = (2 + len(raw_bytes)) // 3
    if n2_groups >= 3:
        enc2 = base64.b64encode(b"\x00\x00" + raw_bytes[: n2_groups * 3 - 2]).decode("ascii")
        enc2_alt = base64.b64encode(b"\xff\xff" + raw_bytes[: n2_groups * 3 - 2]).decode("ascii")
        sub2 = enc2[3:]
        if len(sub2) >= 6 and sub2 == enc2_alt[3:]:
            needles.append(sub2)
    return needles


_B64_PREFIX_NEEDLES: list[tuple[str, str]] = [
    (label, needle)
    for label, raw in _B64_SENSITIVE_PREFIXES
    for needle in _alignment_needles(raw.encode("utf-8"))
]

URL_RE = re.compile(r"https?://[^\s)>\]\"'`]+", re.IGNORECASE)


def find_leaks(body: str) -> list[str]:
    """Return triggered leak rule descriptions (empty when the text is clean)."""
    hits: list[str] = []
    for label, pattern in LEAK_PATTERNS:
        if pattern.search(body):
            hits.append(label)
    for label, needle in _B64_PREFIX_NEEDLES:
        if needle in body and label not in hits:
            hits.append(label)
    return hits


def find_disallowed_urls(body: str, repo: str) -> list[str]:
    """Return URLs outside https://github.com/<repo>/ (used for malware warnings)."""
    expected_prefix = f"/{repo.lower()}/"
    bad: list[str] = []
    for match in URL_RE.finditer(body):
        url = match.group(0)
        try:
            parsed = urllib.parse.urlparse(url)
            port = parsed.port
        except ValueError:
            bad.append(url)
            continue
        raw_path = parsed.path or "/"
        decoded_path = raw_path
        for _ in range(3):
            next_decoded = urllib.parse.unquote(decoded_path)
            if next_decoded == decoded_path:
                break
            decoded_path = next_decoded
        raw_segments = raw_path.split("/")
        decoded_segments = decoded_path.replace("\\", "/").split("/")
        has_traversal = (
            "\\" in raw_path
            or "\\" in decoded_path
            or "%" in decoded_path
            or any(seg in (".", "..") for seg in raw_segments)
            or any(seg in (".", "..") for seg in decoded_segments)
        )
        normalized_path = posixpath.normpath(decoded_path)
        if not normalized_path.endswith("/") and decoded_path.endswith("/"):
            normalized_path += "/"
        if (
            parsed.scheme.lower() != "https"
            or (parsed.hostname or "").lower() != "github.com"
            or port not in (None, 443)
            or has_traversal
            or not normalized_path.lower().startswith(expected_prefix)
        ):
            bad.append(url)
    return bad
