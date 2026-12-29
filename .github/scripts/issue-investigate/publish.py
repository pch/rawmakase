#!/usr/bin/env python3
"""Independent, fail-closed publisher for GitHub Actions issue investigation results.

Runs in a separate workflow job from the LLM investigator so the investigator
never holds GitHub write credentials. Independently validates schema, labels,
leak patterns, URL restrictions, live issue state, and deduplication before
calling GitHub.
"""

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

from leak_guard import find_disallowed_urls, find_leaks  # noqa: E402
from preflight import has_mute_request  # noqa: E402

COMMENT_MARKER = "<!-- rawmakase-issue-investigate -->"
ALLOWED_LABELS = frozenset(
    {
        "ready-for-impl",
        "needs-info",
        "low-effort-report",
        "question",
        "bug",
        "enhancement",
        "documentation",
        "camera-support",
        "lightroom-parity",
        "accessibility",
    }
)
MAINTAINER_ASSOCIATIONS = frozenset({"OWNER", "MEMBER", "COLLABORATOR"})
MAX_SUMMARY_CHARS = 3500
MAX_WARNING_CHARS = 2500
MAX_REPRO_CHARS = 6000


class PublishValidationError(Exception):
    """Raised when an investigation payload fails safety or schema validation."""


def compute_label_delta(
    current_labels: set[str],
    add_labels: list[str],
    remove_labels: list[str],
    *,
    malware_warning: bool,
    posting_comment: bool = True,
) -> tuple[list[str], list[str]]:
    """Compute safe, invariant-preserving (to_add, to_remove) label lists."""
    if malware_warning:
        return ([], [])

    clean_add = [lbl for lbl in dict.fromkeys(add_labels) if lbl in ALLOWED_LABELS]
    clean_remove = [lbl for lbl in dict.fromkeys(remove_labels) if lbl in ALLOWED_LABELS]

    # Never add low-effort-report silently without a comment asking for missing details.
    if not posting_comment and "low-effort-report" not in current_labels:
        clean_add = [lbl for lbl in clean_add if lbl != "low-effort-report"]

    # Never remove a label we are also adding.
    add_set = set(clean_add)
    clean_remove = [lbl for lbl in clean_remove if lbl not in add_set]

    resulting = (current_labels - set(clean_remove)) | add_set
    # Invariant: never apply ready-for-impl alongside question, needs-info, or low-effort-report.
    if resulting & {"question", "needs-info", "low-effort-report"}:
        clean_add = [lbl for lbl in clean_add if lbl != "ready-for-impl"]
        if "ready-for-impl" in current_labels and "ready-for-impl" not in clean_remove:
            clean_remove.append("ready-for-impl")

    to_add = [lbl for lbl in clean_add if lbl not in current_labels]
    to_remove = [lbl for lbl in clean_remove if lbl in current_labels]
    return (to_add, to_remove)


def render_comment(payload: dict[str, Any], *, repo: str) -> str:
    """Validate and render the public GitHub comment body (fail-closed)."""
    malware_warning = bool(payload.get("malware_warning"))
    summary = str(payload.get("summary") or "").strip()
    repro_output = str(payload.get("repro_output") or "").strip()

    if not summary:
        raise PublishValidationError("comment summary is empty")

    if malware_warning:
        if len(summary) > MAX_WARNING_CHARS:
            raise PublishValidationError(f"malware warning exceeds {MAX_WARNING_CHARS} chars")
        if not summary.startswith("> [!WARNING]"):
            raise PublishValidationError("malware warning must start with `> [!WARNING]`")
        flagged = str(payload.get("flagged_comment_id") or "").strip()
        if not re.fullmatch(r"(?:issue|[0-9]+)", flagged):
            raise PublishValidationError(f"invalid flagged_comment_id: {flagged!r}")
        if flagged != "issue" and flagged not in summary:
            raise PublishValidationError(f"malware warning must cite flagged comment ID {flagged}")
        bad_urls = find_disallowed_urls(summary, repo)
        if bad_urls:
            raise PublishValidationError(
                "malware warning contains disallowed external URLs: " + ", ".join(bad_urls[:3])
            )
        repro_output = ""
    else:
        if len(summary) > MAX_SUMMARY_CHARS:
            raise PublishValidationError(f"comment summary exceeds {MAX_SUMMARY_CHARS} chars ({len(summary)})")
        # Ensure a blank line after the `@pch — **<Verdict>**` header line.
        summary = re.sub(r"^(@pch\s+[—-]\s+\*\*[^\n]+\*\*)\n(?!\n)", r"\1\n\n", summary)
        if len(repro_output) > MAX_REPRO_CHARS:
            repro_output = repro_output[:MAX_REPRO_CHARS] + "\n... [truncated]"

    parts = [COMMENT_MARKER, summary]
    if repro_output:
        longest_backticks = max((len(m.group(0)) for m in re.finditer(r"`+", repro_output)), default=0)
        fence = "`" * max(3, longest_backticks + 1)
        parts.append(
            f"\n<details><summary>Repro & test output</summary>\n\n{fence}text\n{repro_output}\n{fence}\n\n</details>"
        )

    model = str(payload.get("model") or "unknown")
    turns = int(payload.get("turns") or 0)
    in_tok = int(payload.get("input_tokens") or 0)
    out_tok = int(payload.get("output_tokens") or 0)
    run_url = str(payload.get("run_url") or "").strip()
    footer = f"_Investigated by RAWmakase Sous Chef using `{model}` · {turns} turns · {in_tok:,} in / {out_tok:,} out tokens"
    if run_url.startswith(f"https://github.com/{repo}/actions/runs/"):
        footer += f" · [view run]({run_url})"
    footer += "._"
    parts.append(f"\n{footer}")

    body = "\n".join(parts)
    leaks = find_leaks(body)
    if leaks:
        raise PublishValidationError("refused to publish due to leak_guard match: " + ", ".join(leaks))
    return body


def already_warned_about(comments: list[dict[str, Any]], flagged_target: str) -> bool:
    """Return True if a bot or maintainer already posted a warning for flagged_target."""
    target_lower = flagged_target.strip().lower()
    if not target_lower:
        return False
    flagged_created_at = ""
    flagged_author = ""
    if target_lower.isdigit():
        flagged_id = int(target_lower)
        for c in comments:
            if c.get("id") == flagged_id:
                flagged_created_at = str(c.get("created_at") or "")
                flagged_author = ((c.get("user") or {}).get("login") or "").lower()
                break

    for c in reversed(comments):
        user = c.get("user") or {}
        assoc = (c.get("author_association") or "").upper()
        is_trusted = (user.get("type") == "Bot") or (assoc in MAINTAINER_ASSOCIATIONS)
        if not is_trusted:
            continue
        body = c.get("body") or ""
        is_warning = "[!WARNING]" in body or "do not run" in body.lower()
        if not is_warning:
            continue
        if target_lower == "issue" or target_lower in body.lower():
            return True
        # Legacy warning without numeric ID: match only if it does not cite a
        # different comment ID AND is associated with the flagged author.
        cited_ids = set(re.findall(r"\b\d{5,}\b", body))
        if cited_ids:
            continue
        if (
            flagged_created_at
            and str(c.get("created_at") or "") > flagged_created_at
            and flagged_author
            and f"`{flagged_author}`" in body.lower()
        ):
            return True
    return False


def is_duplicate_comment(comments: list[dict[str, Any]], summary: str) -> bool:
    """Return True if the latest bot investigation comment already has the same summary."""
    norm = " ".join(summary.split())
    if not norm:
        return False
    for c in reversed(comments):
        user = c.get("user") or {}
        if (user.get("type") or "") != "Bot":
            continue
        body = c.get("body") or ""
        if COMMENT_MARKER in body:
            return norm in " ".join(body.split())
    return False


def maintainer_replied_after(comments: list[dict[str, Any]], trigger_updated_at: str) -> bool:
    """Return True if a maintainer posted a comment strictly after trigger_updated_at."""
    if not trigger_updated_at:
        return False
    for c in reversed(comments):
        assoc = (c.get("author_association") or "").upper()
        created = str(c.get("created_at") or "")
        if assoc in MAINTAINER_ASSOCIATIONS and created > trigger_updated_at:
            return True
    return False


def _gh_api(args: list[str]) -> str:
    proc = subprocess.run(["gh", *args], capture_output=True, text=True, check=False)
    if proc.returncode != 0:
        raise RuntimeError(f"gh {' '.join(args)} failed (exit {proc.returncode}): {proc.stderr.strip()}")
    return proc.stdout


def _gh_api_json(endpoint: str, *, paginate: bool = False) -> Any:
    cmd = ["api"]
    if paginate:
        cmd.extend(["--paginate", "--slurp"])
    cmd.append(endpoint)
    data = json.loads(_gh_api(cmd))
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
    parser = argparse.ArgumentParser(description="Validate and publish issue investigation result.")
    parser.add_argument("--result-json", required=True, type=Path)
    parser.add_argument("--repo", required=True)
    parser.add_argument("--expected-issue-number", required=True, type=int)
    parser.add_argument("--dry-run", action="store_true")
    args = parser.parse_args()

    payload = json.loads(args.result_json.read_text(encoding="utf-8"))
    if int(payload.get("issue_number") or 0) != args.expected_issue_number:
        raise PublishValidationError(
            f"issue_number mismatch: payload has {payload.get('issue_number')}, expected {args.expected_issue_number}"
        )
    if str(payload.get("repo") or "").lower() != args.repo.lower():
        raise PublishValidationError(f"repo mismatch: payload has {payload.get('repo')!r}, expected {args.repo!r}")

    issue = _gh_api_json(f"repos/{args.repo}/issues/{args.expected_issue_number}")
    if issue.get("pull_request") is not None:
        print(json.dumps({"published": False, "reason": "pull_request"}))
        return 0

    force_investigate = bool(payload.get("force_investigate"))
    malware_warning = bool(payload.get("malware_warning"))
    if (issue.get("state") or "").lower() != "open" and not force_investigate:
        print(json.dumps({"published": False, "reason": "issue_closed"}))
        return 0

    current_labels = {lbl.get("name") for lbl in (issue.get("labels") or []) if lbl.get("name")}

    comments = _gh_api_json(f"repos/{args.repo}/issues/{args.expected_issue_number}/comments", paginate=True)
    if not force_investigate and not malware_warning:
        if has_mute_request(comments):
            print(json.dumps({"published": False, "reason": "muted_by_user"}))
            return 0
        if maintainer_replied_after(comments, str(payload.get("trigger_updated_at") or "")):
            print(json.dumps({"published": False, "reason": "maintainer_replied_meanwhile"}))
            return 0

    should_comment = bool(payload.get("post_comment"))
    skip_comment_reason = ""
    rendered_body = ""
    if should_comment:
        if malware_warning:
            flagged = str(payload.get("flagged_comment_id") or "").strip()
            if already_warned_about(comments, flagged):
                should_comment = False
                skip_comment_reason = "already_warned"
        elif is_duplicate_comment(comments, str(payload.get("summary") or "")):
            should_comment = False
            skip_comment_reason = "duplicate_comment"

        if should_comment:
            rendered_body = render_comment(payload, repo=args.repo)

    # Preserve low-effort-report on retry when the required comment was already posted.
    has_comment = should_comment or (skip_comment_reason == "duplicate_comment")
    to_add, to_remove = compute_label_delta(
        current_labels,
        list(payload.get("add_labels") or []),
        list(payload.get("remove_labels") or []),
        malware_warning=malware_warning,
        posting_comment=has_comment,
    )
    if to_add:
        repo_labels = {
            lbl.get("name")
            for lbl in _gh_api_json(f"repos/{args.repo}/labels?per_page=100", paginate=True)
            if lbl.get("name")
        }
        to_add = [lbl for lbl in to_add if lbl in repo_labels]

    if args.dry_run:
        print(
            json.dumps(
                {
                    "dry_run": True,
                    "issue": args.expected_issue_number,
                    "to_add": to_add,
                    "to_remove": to_remove,
                    "would_comment": should_comment,
                    "skip_comment_reason": skip_comment_reason,
                },
                indent=2,
            )
        )
        return 0

    # Post the comment BEFORE editing labels so a transient comment failure can
    # never leave an orphaned `low-effort-report` auto-close label behind.
    comment_url = ""
    if should_comment and rendered_body:
        with tempfile.NamedTemporaryFile("w", encoding="utf-8", suffix=".md", delete=False) as tf:
            tf.write(rendered_body)
            tmp_path = Path(tf.name)
        try:
            out = _gh_api(
                [
                    "issue",
                    "comment",
                    str(args.expected_issue_number),
                    "--repo",
                    args.repo,
                    "--body-file",
                    str(tmp_path),
                ]
            )
            for line in out.splitlines():
                if line.strip().startswith("https://github.com/"):
                    comment_url = line.strip()
        finally:
            if tmp_path.exists():
                tmp_path.unlink()

    if to_add:
        _gh_api(
            [
                "issue",
                "edit",
                str(args.expected_issue_number),
                "--repo",
                args.repo,
                *(arg for lbl in to_add for arg in ("--add-label", lbl)),
            ]
        )
    if to_remove:
        _gh_api(
            [
                "issue",
                "edit",
                str(args.expected_issue_number),
                "--repo",
                args.repo,
                *(arg for lbl in to_remove for arg in ("--remove-label", lbl)),
            ]
        )

    print(
        json.dumps(
            {
                "published": True,
                "issue": args.expected_issue_number,
                "added_labels": to_add,
                "removed_labels": to_remove,
                "commented": bool(comment_url),
                "comment_url": comment_url,
                "skip_comment_reason": skip_comment_reason,
            },
            indent=2,
        )
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
