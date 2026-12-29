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

# Every prefix is a multiple of 3 bytes (6 or 9 bytes) so its base64 encoding
# matches regardless of following bytes.
_B64_SENSITIVE_PREFIXES: tuple[tuple[str, str], ...] = (
    ("base64 PEM header", "-----BEGI"),
    ("base64 /home/ path", "/home/"),
    ("base64 /Users/ path", "/Users"),
    ("base64 GitHub PAT", "github_pa"),
    ("base64 Anthropic key", "sk-ant"),
    ("base64 OpenAI proj key", "sk-pro"),
)

_B64_PREFIX_NEEDLES: list[tuple[str, str]] = [
    (label, base64.b64encode(raw.encode("utf-8")).decode("ascii"))
    for label, raw in _B64_SENSITIVE_PREFIXES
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
        normalized_path = posixpath.normpath(parsed.path or "/")
        if not normalized_path.endswith("/") and (parsed.path or "").endswith("/"):
            normalized_path += "/"
        if (
            parsed.scheme.lower() != "https"
            or (parsed.hostname or "").lower() != "github.com"
            or port not in (None, 443)
            or ".." in (parsed.path or "").split("/")
            or not normalized_path.lower().startswith(expected_prefix)
        ):
            bad.append(url)
    return bad
