#!/usr/bin/env python3
"""Deterministic preflight gate and read-only related issue/PR search.

Fetches the issue, thread comments, and candidate duplicate issues / related PRs
using a read-only GitHub token, then decides whether investigation should run
and whether Rust/attachment tooling is needed.
"""

from __future__ import annotations

import argparse
import json
import os
import re
import subprocess
import sys
import urllib.parse
from pathlib import Path
from typing import Any

SCRIPT_DIR = Path(__file__).resolve().parent
sys.path.insert(0, str(SCRIPT_DIR))

from attachments import extract_attachment_urls  # noqa: E402

MAINTAINER_ASSOCIATIONS = {"OWNER", "MEMBER", "COLLABORATOR"}

# High-confidence ClickFix / fake-fix remote code execution signatures.
CLICKFIX_PATTERNS: tuple[re.Pattern[str], ...] = (
    re.compile(r"\biex\s*\(\s*(?:irm|iwr|invoke-restmethod|invoke-webrequest)\b", re.IGNORECASE),
    re.compile(
        r"\binvoke-expression\b[^\n]{0,120}\b(?:invoke-restmethod|invoke-webrequest|downloadstring)\b",
        re.IGNORECASE,
    ),
    re.compile(
        r"\bpowershell(?:\.exe)?\b[^\n]{0,100}(?:-(?:enc|encodedcommand)\b|-w(?:indowstyle)?\s+hidden\b)",
        re.IGNORECASE,
    ),
    re.compile(r"\b(?:curl|wget)\b[^\n|]{0,160}\|\s*(?:ba|z)?sh\b", re.IGNORECASE),
    re.compile(r"\b(?:mshta(?:\.exe)?\s+https?://|certutil(?:\.exe)?\s+-urlcache|bitsadmin\s+/transfer)\b", re.IGNORECASE),
)

TRIVIAL_PHRASES = frozenset(
    {
        "thanks", "thank you", "thx", "ty", "+1", "me too", "same", "same here",
        "following", "subscribed", "bump", "ping", "ok", "okay", "got it", "cheers",
    }
)
TRIVIAL_STRIP_CHARS = " \t\r\n.!?,;:-_~👍🙏❤️❤🎉👀✅"

MUTE_REQUEST_RE = re.compile(
    r"(?:(?<!\w)/mute\b|\b(?:mute\s+(?:the\s+)?bot|stop\s+(?:the\s+)?bot|bot\s+stop|"
    r"please\s+stop\s+replying|stop\s+commenting|unsubscribe\s+bot)\b)",
    re.IGNORECASE,
)

SEARCH_STOPWORDS = frozenset(
    {
        "the", "and", "for", "with", "that", "this", "from", "when", "into", "does",
        "not", "cant", "cannot", "dont", "after", "before", "about", "have", "has",
        "using", "used", "work", "working", "issue", "bug", "feature", "request",
        "rawmakase", "please", "add", "support", "make", "option", "allow", "should",
        "would", "could", "there", "their", "while", "where", "which", "your", "some",
    }
)


def is_clickfix_text(text: str) -> bool:
    """Return True if text contains a high-confidence ClickFix/RCE payload pattern."""
    if not text:
        return False
    return any(p.search(text) for p in CLICKFIX_PATTERNS)


def is_trivial_comment(body: str) -> bool:
    """Return True for short noise comments ('thanks', '+1', emoji) with no links/code."""
    stripped = (body or "").strip()
    if not stripped:
        return True
    if "```" in stripped or "http://" in stripped or "https://" in stripped:
        return False
    if len(stripped) > 48:
        return False
    # Linear-time token check (avoids nested-quantifier regex backtracking).
    cleaned = " ".join(
        tok.strip(TRIVIAL_STRIP_CHARS).lower()
        for tok in stripped.split()
    ).strip()
    if not cleaned:
        return True
    tokens = cleaned.split()
    i = 0
    while i < len(tokens):
        if i + 1 < len(tokens) and f"{tokens[i]} {tokens[i + 1]}" in TRIVIAL_PHRASES:
            i += 2
            continue
        if tokens[i] in TRIVIAL_PHRASES:
            i += 1
            continue
        return False
    return True


def has_mute_request(comments: list[dict[str, Any]]) -> bool:
    """Return True if any non-bot comment explicitly asked the bot to stop."""
    for comment in comments:
        user = comment.get("user") or {}
        if (user.get("type") or "") == "Bot":
            continue
        body = comment.get("body") or ""
        if MUTE_REQUEST_RE.search(body):
            return True
    return False


def latest_human_comment(comments: list[dict[str, Any]]) -> dict[str, Any] | None:
    """Return the most recent non-Bot comment, or None."""
    for comment in reversed(comments):
        user = comment.get("user") or {}
        if (user.get("type") or "") != "Bot":
            return comment
    return None


def is_investigate_command(body: str) -> bool:
    """Return True if a comment begins with `/investigate`."""
    stripped = (body or "").strip()
    if not stripped:
        return False
    first_line = stripped.splitlines()[0].strip()
    return bool(re.fullmatch(r"/investigate(?:\s+.*)?", first_line, re.IGNORECASE))


def build_search_keywords(title: str, *, max_terms: int = 6) -> list[str]:
    """Extract clean, high-signal search keywords from an issue title."""
    raw_tokens = re.findall(r"[A-Za-z0-9][A-Za-z0-9._-]{1,30}", title or "")
    seen: set[str] = set()
    terms: list[str] = []
    for tok in raw_tokens:
        clean = tok.strip("._-")
        low = clean.lower()
        if len(low) < 3 or low in SEARCH_STOPWORDS or low in seen:
            continue
        if low.isdigit():
            continue
        seen.add(low)
        terms.append(clean)
        if len(terms) >= max_terms:
            break
    return terms


def _format_related_item(item: dict[str, Any]) -> dict[str, Any]:
    body_snippet = " ".join((item.get("body") or "").split())[:220]
    pr_info = item.get("pull_request")
    return {
        "number": item.get("number"),
        "title": item.get("title") or "",
        "state": item.get("state") or "",
        "merged": bool(isinstance(pr_info, dict) and pr_info.get("merged_at")),
        "labels": [lbl.get("name") for lbl in (item.get("labels") or []) if lbl.get("name")],
        "html_url": item.get("html_url") or "",
        "updated_at": item.get("updated_at") or "",
        "snippet": body_snippet,
    }


def search_related_items(
    repo: str,
    title: str,
    *,
    exclude_number: int,
    max_issues: int = 8,
    max_prs: int = 6,
) -> dict[str, Any]:
    """Search GitHub (read-only) for candidate duplicate issues and related PRs."""
    keywords = build_search_keywords(title)
    if not keywords:
        return {"keywords": [], "issues": [], "prs": [], "error": ""}

    # Use up to 5 keywords for broad-enough recall without returning empty results.
    query_terms = " ".join(keywords[:5])
    issues: list[dict[str, Any]] = []
    prs: list[dict[str, Any]] = []
    errors: list[str] = []

    for kind, limit, target_list in (
        ("issue", max_issues, issues),
        ("pr", max_prs, prs),
    ):
        q = f"repo:{repo} is:{kind} {query_terms}"
        endpoint = f"search/issues?q={urllib.parse.quote(q, safe='')}&per_page={limit + 2}"
        try:
            data = _gh_api_json(endpoint, paginate=False)
            for item in (data.get("items") or []):
                if item.get("number") == exclude_number:
                    continue
                target_list.append(_format_related_item(item))
                if len(target_list) >= limit:
                    break
        except Exception as exc:
            errors.append(f"{kind} search failed: {exc}")

    return {
        "keywords": keywords[:5],
        "issues": issues,
        "prs": prs,
        "error": "; ".join(errors),
    }


def decide_preflight(
    issue: dict[str, Any],
    comments: list[dict[str, Any]],
    *,
    event_name: str,
    event_action: str = "",
    trigger_comment_id: int | None = None,
) -> dict[str, Any]:
    """Pure decision logic for preflight gating (unit-testable without network)."""
    base = {
        "should_run": False,
        "skip_reason": "",
        "needs_rust_env": False,
        "force_investigate": False,
        "malware_fast_path": False,
        "run_mode": "initial",
        "trigger_comment_id": str(trigger_comment_id or ""),
        "trigger_updated_at": "",
    }

    if issue.get("pull_request") is not None:
        return {**base, "skip_reason": "pull_request"}

    state = (issue.get("state") or "").lower()
    if state != "open" and event_name != "workflow_dispatch":
        return {**base, "skip_reason": f"issue_state_{state or 'unknown'}"}

    labels = {((lbl.get("name") or "").lower()) for lbl in (issue.get("labels") or [])}

    trigger_comment: dict[str, Any] | None = None
    if trigger_comment_id:
        for c in comments:
            if c.get("id") == trigger_comment_id:
                trigger_comment = c
                break

    if trigger_comment is not None:
        trigger_updated_at = str(trigger_comment.get("created_at") or "")
    else:
        trigger_updated_at = str(issue.get("updated_at") or issue.get("created_at") or "")
    base["trigger_updated_at"] = trigger_updated_at

    if event_name == "issue_comment":
        if trigger_comment is None:
            return {**base, "skip_reason": "comment_not_found"}
        user_type = ((trigger_comment.get("user") or {}).get("type") or "")
        if user_type == "Bot":
            return {**base, "skip_reason": "bot_comment"}

    # Determine whether this run was explicitly forced by a maintainer.
    force_investigate = event_name == "workflow_dispatch"
    trigger_is_maintainer = False
    if event_name == "issue_comment" and trigger_comment is not None:
        assoc = (trigger_comment.get("author_association") or "").upper()
        trigger_is_maintainer = assoc in MAINTAINER_ASSOCIATIONS
        if trigger_is_maintainer and is_investigate_command(trigger_comment.get("body") or ""):
            force_investigate = True
    else:
        assoc = (issue.get("author_association") or "").upper()
        trigger_is_maintainer = assoc in MAINTAINER_ASSOCIATIONS
    base["force_investigate"] = force_investigate

    # Check high-confidence ClickFix / malware spam for untrusted users first.
    if not force_investigate and not trigger_is_maintainer:
        if event_name == "issue_comment" and trigger_comment is not None:
            check_text = trigger_comment.get("body") or ""
        else:
            check_text = f"{issue.get('title') or ''}\n{issue.get('body') or ''}"
        if is_clickfix_text(check_text):
            return {
                **base,
                "should_run": True,
                "skip_reason": "",
                "needs_rust_env": False,
                "malware_fast_path": True,
                "run_mode": "malware",
            }

    if not force_investigate:
        if has_mute_request(comments):
            return {**base, "skip_reason": "muted_by_user"}

        if event_name == "issue_comment" and trigger_comment is not None:
            if trigger_is_maintainer:
                return {**base, "skip_reason": "maintainer_comment"}
            if is_trivial_comment(trigger_comment.get("body") or ""):
                return {**base, "skip_reason": "trivial_comment"}

        last_human = latest_human_comment(comments)
        if last_human is not None:
            last_assoc = (last_human.get("author_association") or "").upper()
            if last_assoc in MAINTAINER_ASSOCIATIONS:
                return {**base, "skip_reason": "maintainer_replied_last"}

    if force_investigate:
        run_mode = "deep"
    elif event_name == "issue_comment":
        run_mode = "followup"
    else:
        run_mode = "initial"

    # Decide if Rust + attachment tools are worth preparing for this run.
    all_texts = [issue.get("body") or "", *(c.get("body") or "" for c in comments)]
    has_attachments = bool(extract_attachment_urls(all_texts))
    new_comment_has_attachments = bool(
        trigger_comment is not None and extract_attachment_urls([trigger_comment.get("body") or ""])
    )
    code_labels = {"bug", "camera-support", "lightroom-parity", "accessibility"}
    non_code_labels = {"question", "documentation", "enhancement"}

    if force_investigate or has_attachments or new_comment_has_attachments:
        needs_rust_env = True
    elif labels and labels.issubset(non_code_labels):
        needs_rust_env = False
    elif run_mode == "followup" and "low-effort-report" in labels:
        # Pure-text reply to a low-effort report with no uploads: fast check without Rust build env.
        needs_rust_env = False
    elif labels & code_labels:
        needs_rust_env = True
    else:
        # Newly opened unlabeled issue: prepare Rust env in case it's a concrete bug.
        needs_rust_env = run_mode != "followup"

    return {
        **base,
        "should_run": True,
        "skip_reason": "",
        "needs_rust_env": needs_rust_env,
        "malware_fast_path": False,
        "run_mode": run_mode,
    }


def _gh_api_json(endpoint: str, *, paginate: bool = False) -> Any:
    cmd = ["gh", "api"]
    if paginate:
        cmd.extend(["--paginate", "--slurp"])
    cmd.append(endpoint)
    proc = subprocess.run(cmd, capture_output=True, text=True, check=False)
    if proc.returncode != 0:
        raise RuntimeError(f"gh api {endpoint} failed (exit {proc.returncode}): {proc.stderr.strip()}")
    data = json.loads(proc.stdout)
    if paginate and isinstance(data, list):
        flattened: list[Any] = []
        for page in data:
            if isinstance(page, list):
                flattened.extend(page)
            else:
                flattened.append(page)
        return flattened
    return data


def _write_github_output(outputs: dict[str, Any]) -> None:
    out_file = os.environ.get("GITHUB_OUTPUT")
    if not out_file:
        return
    with open(out_file, "a", encoding="utf-8") as fh:
        for key, value in outputs.items():
            if isinstance(value, bool):
                rendered = "true" if value else "false"
            else:
                rendered = str(value)
            fh.write(f"{key}={rendered}\n")


def main() -> int:
    parser = argparse.ArgumentParser(description="Preflight gate and related issue/PR search.")
    parser.add_argument("--repo", required=True, help="owner/repo")
    parser.add_argument("--issue-number", required=True, type=int)
    parser.add_argument("--event-name", required=True)
    parser.add_argument("--event-action", default="", help="GitHub event action (e.g. opened, reopened)")
    parser.add_argument("--comment-id", default="", help="Triggering comment ID on issue_comment")
    parser.add_argument("--out-dir", required=True, type=Path)
    args = parser.parse_args()

    trigger_comment_id = int(args.comment_id) if args.comment_id.strip().isdigit() else None
    issue = _gh_api_json(f"repos/{args.repo}/issues/{args.issue_number}")
    comments = _gh_api_json(f"repos/{args.repo}/issues/{args.issue_number}/comments", paginate=True)

    decision = decide_preflight(
        issue,
        comments,
        event_name=args.event_name,
        event_action=args.event_action.strip().lower(),
        trigger_comment_id=trigger_comment_id,
    )

    related: dict[str, Any] = {"keywords": [], "issues": [], "prs": [], "error": ""}
    if decision["should_run"] and not decision["malware_fast_path"]:
        related = search_related_items(
            args.repo,
            issue.get("title") or "",
            exclude_number=args.issue_number,
        )

    args.out_dir.mkdir(parents=True, exist_ok=True)
    event_payload = {
        "repo": args.repo,
        "event_name": args.event_name,
        "event_action": args.event_action.strip().lower(),
        "issue_number": args.issue_number,
        "trigger_comment_id": trigger_comment_id,
        "force_investigate": decision["force_investigate"],
        "malware_fast_path": decision["malware_fast_path"],
        "run_mode": decision["run_mode"],
        "trigger_updated_at": decision["trigger_updated_at"],
        "issue": {
            "number": issue.get("number"),
            "title": issue.get("title") or "",
            "body": issue.get("body") or "",
            "state": issue.get("state") or "",
            "html_url": issue.get("html_url") or "",
            "created_at": issue.get("created_at") or "",
            "updated_at": issue.get("updated_at") or "",
            "author": ((issue.get("user") or {}).get("login") or ""),
            "author_association": issue.get("author_association") or "",
            "labels": [lbl.get("name") for lbl in (issue.get("labels") or []) if lbl.get("name")],
        },
    }
    slim_comments = [
        {
            "id": c.get("id"),
            "html_url": c.get("html_url") or "",
            "created_at": c.get("created_at") or "",
            "author": ((c.get("user") or {}).get("login") or ""),
            "author_type": ((c.get("user") or {}).get("type") or ""),
            "author_association": c.get("author_association") or "",
            "body": c.get("body") or "",
        }
        for c in comments
    ]

    (args.out_dir / "event.json").write_text(json.dumps(event_payload, indent=2), encoding="utf-8")
    (args.out_dir / "thread-comments.json").write_text(json.dumps(slim_comments, indent=2), encoding="utf-8")
    (args.out_dir / "related-items.json").write_text(json.dumps(related, indent=2), encoding="utf-8")

    _write_github_output(decision)
    print(json.dumps({**decision, "related_issues": len(related["issues"]), "related_prs": len(related["prs"])}, indent=2))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
