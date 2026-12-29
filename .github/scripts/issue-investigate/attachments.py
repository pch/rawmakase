"""Safe issue attachment & sample-link fetcher with SSRF, size, and zip-bomb guards."""

from __future__ import annotations

import ipaddress
import lzma
import os
import re
import shutil
import socket
import stat
import urllib.error
import urllib.parse
import urllib.request
import zipfile
import zlib
from pathlib import Path
from typing import Any

MAX_FILES = 5
MAX_FILE_BYTES = 50 * 1024 * 1024  # 50 MiB per download
MAX_TOTAL_BYTES = 100 * 1024 * 1024  # 100 MiB across all downloads
MAX_ZIP_MEMBERS = 20
MAX_ZIP_MEMBER_BYTES = 60 * 1024 * 1024  # 60 MiB uncompressed per member
MAX_ZIP_TOTAL_BYTES = 150 * 1024 * 1024  # 150 MiB uncompressed total per archive
MAX_REDIRECTS = 5
SOCKET_TIMEOUT_SECS = 30
CHUNK_SIZE = 64 * 1024

# Initial hosts allowed in issue text/comments.
INITIAL_HOST_PATTERNS: tuple[re.Pattern[str], ...] = (
    re.compile(r"^github\.com$", re.IGNORECASE),
    re.compile(r"^user-images\.githubusercontent\.com$", re.IGNORECASE),
    re.compile(r"^raw\.githubusercontent\.com$", re.IGNORECASE),
    re.compile(r"^drive\.google\.com$", re.IGNORECASE),
    re.compile(r"^drive\.usercontent\.google\.com$", re.IGNORECASE),
    re.compile(r"^raw\.pixls\.us$", re.IGNORECASE),
)

# Additional hosts permitted only as HTTPS redirect targets from an allowed initial host.
REDIRECT_HOST_PATTERNS: tuple[re.Pattern[str], ...] = (
    *INITIAL_HOST_PATTERNS,
    re.compile(r"^[a-z0-9-]+\.githubusercontent\.com$", re.IGNORECASE),
    re.compile(r"^github-production-[a-z0-9-]+\.s3(?:\.[a-z0-9-]+)?\.amazonaws\.com$", re.IGNORECASE),
    re.compile(r"^[a-z0-9.-]+\.googleusercontent\.com$", re.IGNORECASE),
)

URL_EXTRACT_RE = re.compile(r"https://[^\s<>()\"'`\]]+", re.IGNORECASE)
GDRIVE_FILE_RE = re.compile(
    r"^https://drive\.google\.com/file/d/([A-Za-z0-9_-]{10,})(?:/|$|\?)",
    re.IGNORECASE,
)
GDRIVE_OPEN_RE = re.compile(
    r"^https://drive\.google\.com/(?:open|uc)\?",
    re.IGNORECASE,
)

RAW_EXTENSIONS = {
    ".arw", ".cr2", ".cr3", ".crw", ".dng", ".erf", ".fff", ".iiq", ".kdc",
    ".mef", ".mos", ".mrw", ".nef", ".nrw", ".orf", ".ori", ".pef", ".raf",
    ".raw", ".rw2", ".rwl", ".sr2", ".srf", ".srw", ".x3f", ".heic", ".heif",
    ".hif", ".jxl", ".tif", ".tiff",
}
IMAGE_EXTENSIONS = {".png", ".jpg", ".jpeg", ".webp", ".gif"}
TEXT_EXTENSIONS = {".xmp", ".txt", ".log", ".json", ".toml", ".xml", ".dcp", ".lcp", ".cube"}


class AttachmentError(Exception):
    """Raised when an attachment URL or archive fails safety checks."""


def _matches_any(host: str, patterns: tuple[re.Pattern[str], ...]) -> bool:
    return any(p.match(host) for p in patterns)


def is_allowed_initial_url(url: str) -> bool:
    """Return True if a URL found in issue text is an allowlisted attachment/sample URL."""
    try:
        parsed = urllib.parse.urlparse(url)
        port = parsed.port
    except ValueError:
        return False
    if parsed.scheme.lower() != "https" or not parsed.hostname or port not in (None, 443):
        return False
    host = parsed.hostname.lower()
    if not _matches_any(host, INITIAL_HOST_PATTERNS):
        return False
    if host == "github.com":
        # Only download uploaded assets/files, never arbitrary repo HTML pages.
        path = parsed.path
        return bool(
            path.startswith("/user-attachments/assets/")
            or path.startswith("/user-attachments/files/")
            or re.match(r"^/[^/]+/[^/]+/files/\d+/", path)
        )
    if host == "raw.pixls.us":
        return parsed.path.startswith("/getfile.php/")
    if host == "drive.google.com":
        return bool(GDRIVE_FILE_RE.match(url) or GDRIVE_OPEN_RE.match(url))
    return True


def normalize_download_url(url: str) -> str:
    """Convert Google Drive viewer links into direct download URLs."""
    m = GDRIVE_FILE_RE.match(url)
    if m:
        file_id = m.group(1)
        return f"https://drive.usercontent.google.com/download?id={file_id}&export=download&confirm=t"
    if GDRIVE_OPEN_RE.match(url):
        parsed = urllib.parse.urlparse(url)
        qs = urllib.parse.parse_qs(parsed.query)
        file_ids = qs.get("id") or []
        if file_ids and re.fullmatch(r"[A-Za-z0-9_-]{10,}", file_ids[0]):
            return f"https://drive.usercontent.google.com/download?id={file_ids[0]}&export=download&confirm=t"
    return url


def extract_attachment_urls(texts: list[str]) -> list[str]:
    """Extract deduplicated allowlisted attachment/sample URLs in order of appearance."""
    seen: set[str] = set()
    urls: list[str] = []
    for text in texts:
        if not text:
            continue
        for match in URL_EXTRACT_RE.finditer(text):
            raw = match.group(0).rstrip(".,;:")
            if not is_allowed_initial_url(raw):
                continue
            normalized = normalize_download_url(raw)
            if normalized not in seen:
                seen.add(normalized)
                urls.append(normalized)
    return urls


def validate_public_host(url: str, *, allow_redirect_hosts: bool) -> None:
    """Validate URL scheme, allowlisted hostname, and globally routable DNS IPs."""
    try:
        parsed = urllib.parse.urlparse(url)
        port = parsed.port
    except ValueError as exc:
        raise AttachmentError(f"invalid URL: {exc}") from exc
    if parsed.scheme.lower() != "https":
        raise AttachmentError(f"blocked non-HTTPS URL scheme: {parsed.scheme!r}")
    if port not in (None, 443):
        raise AttachmentError(f"blocked non-443 port: {port}")
    host = (parsed.hostname or "").lower()
    if not host:
        raise AttachmentError("URL has no hostname")
    patterns = REDIRECT_HOST_PATTERNS if allow_redirect_hosts else INITIAL_HOST_PATTERNS
    if not _matches_any(host, patterns):
        raise AttachmentError(f"host not in allowlist: {host}")

    try:
        infos = socket.getaddrinfo(host, parsed.port or 443, type=socket.SOCK_STREAM)
    except socket.gaierror as exc:
        raise AttachmentError(f"DNS resolution failed for {host}: {exc}") from exc
    if not infos:
        raise AttachmentError(f"DNS returned no addresses for {host}")

    for info in infos:
        ip_str = info[4][0]
        ip = ipaddress.ip_address(ip_str)
        if not ip.is_global or ip.is_multicast or ip.is_private or ip.is_loopback or ip.is_link_local:
            raise AttachmentError(f"blocked non-public IP {ip_str} for host {host}")


class _SafeRedirectHandler(urllib.request.HTTPRedirectHandler):
    def __init__(self) -> None:
        super().__init__()
        self.redirects = 0

    def redirect_request(self, req, fp, code, msg, headers, newurl):  # type: ignore[override]
        self.redirects += 1
        if self.redirects > MAX_REDIRECTS:
            raise AttachmentError(f"exceeded max redirects ({MAX_REDIRECTS})")
        resolved = urllib.parse.urljoin(req.full_url, newurl)
        validate_public_host(resolved, allow_redirect_hosts=True)
        # Never forward Authorization or Cookie headers across redirects.
        new_req = urllib.request.Request(
            resolved,
            headers={"User-Agent": "rawmakase-issue-investigator/1.0"},
        )
        return new_req


def _sanitize_filename(name: str, fallback: str) -> str:
    base = Path(name).name
    cleaned = re.sub(r"[^A-Za-z0-9._-]+", "_", base).strip("._")
    if not cleaned:
        cleaned = fallback
    return cleaned[:120]


def _detect_magic_kind(head: bytes, ext: str) -> tuple[str, str]:
    """Return (kind, suggested_ext) from magic bytes and filename extension."""
    if head.startswith(b"\x89PNG\r\n\x1a\n"):
        return ("image", ".png")
    if head.startswith(b"\xff\xd8\xff"):
        return ("image", ".jpg")
    if head.startswith(b"RIFF") and len(head) >= 12 and head[8:12] == b"WEBP":
        return ("image", ".webp")
    if head.startswith((b"GIF87a", b"GIF89a")):
        return ("image", ".gif")
    if head.startswith(b"PK\x03\x04"):
        return ("archive", ".zip")
    if head.startswith((b"II*\x00", b"MM\x00*", b"II+\x00", b"MM\x00+")):
        return ("raw", ext if ext in RAW_EXTENSIONS else ".tif")
    if len(head) >= 12 and head[4:8] == b"ftyp":
        brand = head[8:12]
        if brand in (b"crx ", b"CRX "):
            return ("raw", ".cr3")
        if brand in (b"heic", b"heix", b"mif1", b"msf1", b"avif"):
            return ("raw", ext if ext in RAW_EXTENSIONS else ".heic")
    if head.startswith(b"FUJIFILMCCD-RAW"):
        return ("raw", ".raf")
    if ext in RAW_EXTENSIONS:
        return ("raw", ext)
    if ext in IMAGE_EXTENSIONS:
        return ("image", ext)
    if ext in TEXT_EXTENSIONS:
        return ("text", ext)
    return ("binary", ext)


def _choose_unique_path(directory: Path, name: str, idx: int) -> Path:
    """Return a non-existent path inside directory without overwriting earlier files."""
    candidate = directory / name
    if not candidate.exists():
        return candidate
    prefix_idx = idx
    while True:
        candidate = directory / f"{prefix_idx}_{name}"
        if not candidate.exists():
            return candidate
        prefix_idx += 1


def safe_extract_zip(zip_path: Path, dest_dir: Path) -> list[dict[str, Any]]:
    """Extract a ZIP archive safely with zip-slip, symlink, and decompression-bomb checks."""
    dest_root = dest_dir.resolve()
    dest_root.mkdir(parents=True, exist_ok=True)
    extracted: list[dict[str, Any]] = []
    total_written = 0

    with zipfile.ZipFile(zip_path, "r") as zf:
        members = [m for m in zf.infolist() if not m.is_dir()]
        if len(members) > MAX_ZIP_MEMBERS:
            raise AttachmentError(
                f"archive has {len(members)} files (limit {MAX_ZIP_MEMBERS}); refusing to unpack"
            )

        for idx, info in enumerate(members, start=1):
            # Reject symlinks and special device entries.
            mode = (info.external_attr >> 16) & 0o170000
            if mode == stat.S_IFLNK:
                raise AttachmentError(f"archive contains symlink member: {info.filename}")

            # Skip macOS AppleDouble junk.
            parts = Path(info.filename).parts
            if any(p == "__MACOSX" for p in parts) or Path(info.filename).name.startswith("._"):
                continue

            if Path(info.filename).is_absolute() or ".." in parts:
                raise AttachmentError(f"archive contains unsafe path: {info.filename}")

            safe_name = _sanitize_filename(info.filename, f"member_{idx}")
            target = _choose_unique_path(dest_root, safe_name, idx).resolve()
            if target.parent != dest_root:
                raise AttachmentError(f"archive member escapes target dir: {info.filename}")

            member_written = 0
            try:
                with zf.open(info, "r") as src, target.open("xb") as dst:
                    while True:
                        chunk = src.read(CHUNK_SIZE)
                        if not chunk:
                            break
                        member_written += len(chunk)
                        total_written += len(chunk)
                        if member_written > MAX_ZIP_MEMBER_BYTES:
                            raise AttachmentError(
                                f"archive member {safe_name} exceeds {MAX_ZIP_MEMBER_BYTES // (1024 * 1024)} MiB limit"
                            )
                        if total_written > MAX_ZIP_TOTAL_BYTES:
                            raise AttachmentError(
                                f"archive exceeds {MAX_ZIP_TOTAL_BYTES // (1024 * 1024)} MiB uncompressed limit"
                            )
                        dst.write(chunk)
            except (RuntimeError, NotImplementedError, zipfile.BadZipFile, zlib.error, lzma.LZMAError, EOFError) as exc:
                if target.exists():
                    target.unlink()
                raise AttachmentError(f"archive member {safe_name} could not be decoded: {exc}") from exc
            except Exception:
                if target.exists():
                    target.unlink()
                raise

            os.chmod(target, 0o644)
            with target.open("rb") as head_fh:
                head = head_fh.read(32)
            kind, _ = _detect_magic_kind(head, target.suffix.lower())
            extracted.append(
                {
                    "filename": str(target.relative_to(dest_root.parent)),
                    "size_bytes": member_written,
                    "kind": kind,
                    "from_archive": zip_path.name,
                }
            )
    return extracted


def _filename_from_response(url: str, headers: Any, fallback: str) -> str:
    cd = headers.get("Content-Disposition") or ""
    m = re.search(r'filename\*?=(?:UTF-8\'\')?"?([^";\r\n]+)"?', cd, re.IGNORECASE)
    if m:
        return _sanitize_filename(urllib.parse.unquote(m.group(1)), fallback)
    parsed = urllib.parse.urlparse(url)
    leaf = Path(urllib.parse.unquote(parsed.path)).name
    if leaf and "." in leaf:
        return _sanitize_filename(leaf, fallback)
    return fallback


def download_issue_attachments(texts: list[str], dest_dir: Path) -> dict[str, Any]:
    """Download allowlisted attachments/links from issue texts into dest_dir safely."""
    dest_dir.mkdir(parents=True, exist_ok=True)
    os.chmod(dest_dir, 0o755)

    urls = extract_attachment_urls(texts)
    if not urls:
        return {"files": [], "errors": [], "skipped_urls": 0}

    skipped_urls = max(0, len(urls) - MAX_FILES)
    selected = urls[:MAX_FILES]
    files: list[dict[str, Any]] = []
    errors: list[str] = []
    total_downloaded = 0

    for idx, url in enumerate(selected, start=1):
        host = urllib.parse.urlparse(url).hostname or "unknown"
        try:
            validate_public_host(url, allow_redirect_hosts=False)
            redirect_handler = _SafeRedirectHandler()
            opener = urllib.request.build_opener(redirect_handler)
            req = urllib.request.Request(
                url,
                headers={"User-Agent": "rawmakase-issue-investigator/1.0"},
            )
            with opener.open(req, timeout=SOCKET_TIMEOUT_SECS) as resp:
                content_type = (resp.headers.get("Content-Type") or "").split(";")[0].strip().lower()
                # Google Drive virus-scan interstitial or HTML login page: reject HTML downloads.
                if content_type in ("text/html", "application/xhtml+xml"):
                    raise AttachmentError(
                        f"URL on {host} returned HTML ({content_type}) instead of a downloadable file"
                    )

                fallback = f"attachment_{idx}"
                name = _sanitize_filename(
                    _filename_from_response(resp.geturl(), resp.headers, fallback),
                    fallback,
                )
                tmp_path = dest_dir / f".part_{idx}_{name}"
                written = 0
                head = b""
                try:
                    with tmp_path.open("wb") as out:
                        while True:
                            chunk = resp.read(CHUNK_SIZE)
                            if not chunk:
                                break
                            if len(head) < 32:
                                head += chunk[: 32 - len(head)]
                            written += len(chunk)
                            if written > MAX_FILE_BYTES:
                                raise AttachmentError(
                                    f"{name} exceeds {MAX_FILE_BYTES // (1024 * 1024)} MiB per-file limit"
                                )
                            if total_downloaded + written > MAX_TOTAL_BYTES:
                                raise AttachmentError(
                                    f"total downloads exceed {MAX_TOTAL_BYTES // (1024 * 1024)} MiB limit"
                                )
                            out.write(chunk)
                except Exception:
                    if tmp_path.exists():
                        tmp_path.unlink()
                    raise

                total_downloaded += written
                ext = Path(name).suffix.lower()
                kind, suggested_ext = _detect_magic_kind(head, ext)
                if not ext and suggested_ext:
                    name = f"{name}{suggested_ext}"
                final_path = _choose_unique_path(dest_dir, name, idx)
                tmp_path.rename(final_path)
                os.chmod(final_path, 0o644)

                if kind == "archive" and zipfile.is_zipfile(final_path):
                    unpack_dir = dest_dir / f"unpacked_{idx}"
                    try:
                        extracted = safe_extract_zip(final_path, unpack_dir)
                    except Exception:
                        shutil.rmtree(unpack_dir, ignore_errors=True)
                        raise
                    os.chmod(unpack_dir, 0o755)
                    files.append(
                        {
                            "filename": final_path.name,
                            "size_bytes": written,
                            "kind": "archive",
                            "source_host": host,
                            "extracted": extracted,
                        }
                    )
                else:
                    files.append(
                        {
                            "filename": final_path.name,
                            "size_bytes": written,
                            "kind": kind,
                            "source_host": host,
                        }
                    )
        except (AttachmentError, urllib.error.URLError, zipfile.BadZipFile, OSError) as exc:
            errors.append(f"attachment #{idx} ({host}): {exc}")

    return {"files": files, "errors": errors, "skipped_urls": skipped_urls}
