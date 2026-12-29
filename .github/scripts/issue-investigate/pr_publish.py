#!/usr/bin/env python3
"""Independent, fail-closed publisher for static PR review results."""

from __future__ import annotations

import argparse
import json
import re
import subprocess
import sys
import tempfile
from pathlib import Path
from typing import Any

SCRIPT_DIR = Path(__file__).resolve().parent
sys.path.insert(0, str(SCRIPT_DIR))

from leak_guard import find_leaks  # noqa: E402
from pr_review import REVIEW_MARKER_RE, VALID_VERDICTS, find_last_reviewed_sha  # noqa: E402

VERDICT_TO_LABEL = {
    "take": "sous-chef: ready",
    "take-after-fixes": "sous-chef: needs-fixes",
    "rethink": "sous-chef: needs-fixes",
    "decline": "sous-chef: needs-decision",
}
STATUS_LABELS = frozenset(VERDICT_TO_LABEL.values())
MAX_REVIEW_CHARS = 20_000


class PrPublishValidationError(Exception):
    """Raised when a PR review payload fails safety or freshness validation."""


def compute_pr_label_delta(
    current_labels: set[str],
    *,
    verdict: str,
    needs_rebase: bool | None,
) -> tuple[list[str], list[str]]:
    """Compute exact (to_add, to_remove) label lists for sous-chef:* and needs-rebase.

    When `needs_rebase` is None (GitHub mergeability still unknown), leave any
    existing `needs-rebase` label untouched.
    """
    target_status = VERDICT_TO_LABEL[verdict]
    to_add: list[str] = []
    to_remove: list[str] = []

    if target_status not in current_labels:
        to_add.append(target_status)
    for lbl in sorted(STATUS_LABELS):
        if lbl != target_status and lbl in current_labels:
            to_remove.append(lbl)

    if needs_rebase is True and "needs-rebase" not in current_labels:
        to_add.append("needs-rebase")
    elif needs_rebase is False and "needs-rebase" in current_labels:
        to_remove.append("needs-rebase")

    return (to_add, to_remove)


def extract_run_id(payload: dict[str, Any]) -> str:
    """Derive a stable run identifier from run_url (e.g. GitHub Actions run ID)."""
    run_url = str(payload.get("run_url") or "").strip()
    m = re.search(r"/actions/runs/([0-9]+)", run_url)
    if m:
        return m.group(1)
    explicit = str(payload.get("run_id") or "").strip()
    return explicit if re.fullmatch(r"[A-Za-z0-9._-]+", explicit) else ""


def find_review_markers(comments: list[dict[str, Any]]) -> list[tuple[str, str]]:
    """Return [(sha, run_id), ...] for all Bot PR review comments in chronological order."""
    found: list[tuple[str, str]] = []
    for c in comments:
        user = c.get("user") or {}
        if (user.get("type") or "") != "Bot":
            continue
        m = REVIEW_MARKER_RE.search(c.get("body") or "")
        if m:
            found.append((m.group(1).lower(), (m.group(2) or "").strip()))
    return found


def render_pr_review(payload: dict[str, Any], *, repo: str) -> str:
    verdict = str(payload.get("verdict") or "")
    if verdict not in VALID_VERDICTS:
        raise PrPublishValidationError(f"invalid verdict: {verdict!r}")
    head_sha = str(payload.get("head_sha") or "").lower()
    if not re.fullmatch(r"[0-9a-f]{40}", head_sha):
        raise PrPublishValidationError(f"invalid head_sha: {head_sha!r}")
    body = str(payload.get("body_markdown") or "").strip()
    if not body:
        raise PrPublishValidationError("review body is empty")
    if len(body) > MAX_REVIEW_CHARS:
        raise PrPublishValidationError(f"review body exceeds {MAX_REVIEW_CHARS} chars")

    model = str(payload.get("model") or "unknown")
    effort = str(payload.get("reasoning_effort") or "high")
    turns = int(payload.get("turns") or 0)
    in_tok = int(payload.get("input_tokens") or 0)
    out_tok = int(payload.get("output_tokens") or 0)
    run_url = str(payload.get("run_url") or "").strip()
    footer = (
        f"_Reviewed by RAWmakase Sous Chef using `{model}` (`{effort}`) · "
        f"{turns} turns · {in_tok:,} in / {out_tok:,} out tokens"
    )
    if run_url.startswith(f"https://github.com/{repo}/actions/runs/"):
        footer += f" · [view run]({run_url})"
    footer += "._"

    run_id = extract_run_id(payload)
    marker = f"<!-- rawmakase-pr-review: {head_sha} run={run_id} -->" if run_id else f"<!-- rawmakase-pr-review: {head_sha} -->"
    rendered = f"{marker}\n{body}\n\n{footer}"
    leaks = find_leaks(rendered)
    if leaks:
        raise PrPublishValidationError("refused to publish PR review due to leak_guard: " + ", ".join(leaks))
    return rendered


def _gh(args: list[str]) -> str:
    proc = subprocess.run(["gh", *args], capture_output=True, text=True, check=False)
    if proc.returncode != 0:
        raise RuntimeError(f"gh {' '.join(args)} failed (exit {proc.returncode}): {proc.stderr.strip()}")
    return proc.stdout


def _gh_api_json(endpoint: str, *, paginate: bool = False) -> Any:
    cmd = ["api"]
    if paginate:
        cmd.extend(["--paginate", "--slurp"])
    cmd.append(endpoint)
    data = json.loads(_gh(cmd))
    if paginate and isinstance(data, list):
        flattened: list[Any] = []
        for page in data:
            if isinstance(page, list):
                flattened.extend(page)
            else:
                flattened.append(page)
        return flattened
    return data


def main() -> int:
    parser = argparse.ArgumentParser(description="Validate and publish static PR review.")
    parser.add_argument("--result-json", required=True, type=Path)
    parser.add_argument("--repo", required=True)
    parser.add_argument("--expected-pr-number", required=True, type=int)
    parser.add_argument("--expected-head-sha", required=True)
    args = parser.parse_args()

    payload = json.loads(args.result_json.read_text(encoding="utf-8"))
    if int(payload.get("pr_number") or 0) != args.expected_pr_number:
        raise PrPublishValidationError("pr_number mismatch")
    if str(payload.get("repo") or "").lower() != args.repo.lower():
        raise PrPublishValidationError("repo mismatch")
    if str(payload.get("head_sha") or "").lower() != args.expected_head_sha.lower():
        raise PrPublishValidationError("head_sha mismatch")

    pr = _gh_api_json(f"repos/{args.repo}/pulls/{args.expected_pr_number}")
    live_head = str(((pr.get("head") or {}).get("sha") or "")).lower()
    if live_head != args.expected_head_sha.lower():
        print(json.dumps({"published": False, "reason": "stale_head_sha", "live_head": live_head}))
        return 0
    if str(pr.get("state") or "").lower() != "open" and not payload.get("force"):
        print(json.dumps({"published": False, "reason": "pr_not_open"}))
        return 0

    comments = _gh_api_json(f"repos/{args.repo}/issues/{args.expected_pr_number}/comments", paginate=True)
    run_id = extract_run_id(payload)
    markers = find_review_markers(comments)
    latest_marker = markers[-1] if markers else ("", "")
    this_run_posted = bool(run_id and any(sha == live_head and rid == run_id for sha, rid in markers))
    other_run_posted_sha = any(sha == live_head and (not run_id or rid != run_id) for sha, rid in markers)

    if this_run_posted:
        # Retry of this exact run (forced or not): skip duplicate comment, and only
        # recover labels if this run is still the latest review for the PR.
        if latest_marker != (live_head, run_id):
            print(json.dumps({"published": False, "reason": "superseded_by_newer_review"}))
            return 0
        already_commented = True
    elif not payload.get("force") and other_run_posted_sha:
        # A different run already reviewed this head SHA; do not overwrite its verdict labels.
        print(json.dumps({"published": False, "reason": "already_reviewed_head_sha"}))
        return 0
    else:
        already_commented = False

    comment_url = ""
    if not already_commented:
        rendered = render_pr_review(payload, repo=args.repo)
        with tempfile.NamedTemporaryFile("w", encoding="utf-8", suffix=".md", delete=False) as tf:
            tf.write(rendered)
            tmp_path = Path(tf.name)
        try:
            out = _gh(
                [
                    "pr",
                    "comment",
                    str(args.expected_pr_number),
                    "--repo",
                    args.repo,
                    "--body-file",
                    str(tmp_path),
                ]
            )
        finally:
            if tmp_path.exists():
                tmp_path.unlink()
        comment_url = next(
            (line.strip() for line in out.splitlines() if line.strip().startswith("https://github.com/")),
            "",
        )

    current_labels = {lbl.get("name") for lbl in (pr.get("labels") or []) if lbl.get("name")}
    mergeable_state = str(pr.get("mergeable_state") or "").lower()
    if mergeable_state == "dirty":
        needs_rebase: bool | None = True
    elif mergeable_state in ("", "unknown"):
        needs_rebase = None
    else:
        needs_rebase = False
    to_add, to_remove = compute_pr_label_delta(
        current_labels,
        verdict=str(payload["verdict"]),
        needs_rebase=needs_rebase,
    )
    if to_add:
        repo_labels = {
            lbl.get("name")
            for lbl in _gh_api_json(f"repos/{args.repo}/labels?per_page=100", paginate=True)
            if lbl.get("name")
        }
        to_add = [lbl for lbl in to_add if lbl in repo_labels]

    if to_add:
        _gh(
            [
                "issue",
                "edit",
                str(args.expected_pr_number),
                "--repo",
                args.repo,
                *(arg for lbl in to_add for arg in ("--add-label", lbl)),
            ]
        )
    if to_remove:
        _gh(
            [
                "issue",
                "edit",
                str(args.expected_pr_number),
                "--repo",
                args.repo,
                *(arg for lbl in to_remove for arg in ("--remove-label", lbl)),
            ]
        )

    print(
        json.dumps(
            {
                "published": bool(comment_url or to_add or to_remove),
                "pr_number": args.expected_pr_number,
                "head_sha": live_head,
                "commented": bool(comment_url),
                "comment_url": comment_url,
                "comment_skipped_duplicate": already_commented,
                "added_labels": to_add,
                "removed_labels": to_remove,
            },
            indent=2,
        )
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
