"""Tests for SignPath Foundation Windows code signing configuration and workflow logic."""
import json
import os
from pathlib import Path
import struct
import subprocess
import sys
import tempfile
import textwrap
import unittest
import xml.etree.ElementTree as ET


ROOT = Path(__file__).resolve().parents[1]
WORKFLOW = ROOT / ".github/workflows/release.yml"
SIGNPATH_DIR = ROOT / "packaging/windows/signpath"
ISS = ROOT / "packaging/windows/rawmakase.iss"
POLICY = ROOT / "CODE_SIGNING_POLICY.md"
README = ROOT / "README.md"
WEBSITE = ROOT / "website/layouts/index.html"
NS = {"sp": "http://signpath.io/artifact-configuration/v1"}

sys.path.insert(0, str(ROOT / "packaging/windows"))
import trim_pe_version  # noqa: E402


def extract_workflow_step_script(job_name: str, step_name: str) -> str:
    text = WORKFLOW.read_text(encoding="utf-8")
    job_marker = f"\n  {job_name}:\n"
    after_job = text.split(job_marker, 1)[1]
    step_marker = f"      - name: {step_name}\n"
    after_step = after_job.split(step_marker, 1)[1]
    run_marker = "        run: |\n"
    after_run = after_step.split(run_marker, 1)[1]
    lines = []
    for line in after_run.splitlines():
        if line and not line.startswith("          "):
            break
        lines.append(line)
    return textwrap.dedent("\n".join(lines)) + "\n"


def extract_job_block(job_name: str) -> str:
    text = WORKFLOW.read_text(encoding="utf-8")
    after_job = text.split(f"\n  {job_name}:\n", 1)[1]
    lines = []
    for line in after_job.splitlines():
        if line and not line.startswith("    "):
            break
        lines.append(line)
    return "\n".join(lines)


def build_synthetic_pe(strings: dict[str, str], pe64: bool = False, signed: bool = False, overlay: bytes = b"INNO_OVERLAY_PAYLOAD") -> bytes:
    """Construct a minimal valid PE32/PE32+ binary with an RT_VERSION StringFileInfo block."""
    def pad4(buf: bytes) -> bytes:
        rem = len(buf) % 4
        return buf + (b"\x00" * (4 - rem) if rem else b"")

    def make_node(key: str, value: bytes, w_val_len: int, w_type: int, children: list[bytes] = ()) -> bytes:
        header_and_key = pad4(struct.pack("<HHH", 0, w_val_len, w_type) + (key + "\x00").encode("utf-16-le"))
        body = header_and_key + pad4(value) if value else header_and_key
        for child in children:
            body = pad4(body) + child
        return struct.pack("<H", len(body)) + body[2:]

    string_nodes = []
    for k, v in strings.items():
        val_bytes = (v + "\x00").encode("utf-16-le")
        string_nodes.append(make_node(k, val_bytes, len(v) + 1, 1))
    table = make_node("000004b0", b"", 0, 1, string_nodes)
    sfi = make_node("StringFileInfo", b"", 0, 1, [table])
    fixed = struct.pack("<13I", 0xFEEF04BD, 0x00010000, 0, 0, 0, 0, 0x3F, 0, 4, 1, 0, 0, 0)
    version_block = make_node("VS_VERSION_INFO", fixed, len(fixed), 0, [sfi])

    # Build a 3-level resource directory inside a single .rsrc section at RVA 0x1000, raw offset 0x200.
    rsrc_rva = 0x1000
    rsrc_raw = 0x200
    # 3 directories (each 16 + 8 = 24 bytes) + 1 data entry (16 bytes) = 88 bytes -> align to 0x60.
    dir1 = struct.pack("<IIHHHHII", 0, 0, 0, 0, 0, 1, 16, 0x80000000 | 24)
    dir2 = struct.pack("<IIHHHHII", 0, 0, 0, 0, 0, 1, 1, 0x80000000 | 48)
    dir3 = struct.pack("<IIHHHHII", 0, 0, 0, 0, 0, 1, 0x0409, 72)
    data_entry = struct.pack("<IIII", rsrc_rva + 0x60, len(version_block), 0, 0)
    rsrc_sec = (dir1 + dir2 + dir3 + data_entry).ljust(0x60, b"\x00") + version_block
    rsrc_padded = rsrc_sec + b"\x00" * ((0x200 - len(rsrc_sec) % 0x200) % 0x200)

    pe_off = 0x80
    opt_size = 240 if pe64 else 224
    dos = bytearray(pe_off)
    dos[:2] = b"MZ"
    struct.pack_into("<I", dos, 0x3C, pe_off)
    coff = struct.pack("<HHIIIHH", 0x8664 if pe64 else 0x014C, 1, 0, 0, 0, opt_size, 0x0002)
    opt = bytearray(opt_size)
    struct.pack_into("<H", opt, 0, 0x20B if pe64 else 0x10B)
    dd_off = 112 if pe64 else 96
    struct.pack_into("<II", opt, dd_off + 2 * 8, rsrc_rva, len(rsrc_sec))
    if signed:
        struct.pack_into("<II", opt, dd_off + 4 * 8, rsrc_raw + len(rsrc_padded), 128)
    sec_hdr = struct.pack("<8sIIIIIIHHI", b".rsrc\x00\x00\x00", len(rsrc_sec), rsrc_rva, len(rsrc_padded), rsrc_raw, 0, 0, 0, 0, 0x40000040)
    headers = bytes(dos) + b"PE\0\0" + coff + bytes(opt) + sec_hdr
    assert len(headers) <= rsrc_raw
    return headers.ljust(rsrc_raw, b"\x00") + rsrc_padded + overlay


class SignPathArtifactConfigTests(unittest.TestCase):
    def test_windows_binaries_config_enforces_metadata_and_excludes_third_party_dlls(self):
        xml_path = SIGNPATH_DIR / "windows-binaries.xml"
        root = ET.parse(xml_path).getroot()
        self.assertEqual(root.tag, "{http://signpath.io/artifact-configuration/v1}artifact-configuration")

        params = {p.attrib["name"]: p.attrib.get("required") for p in root.findall("./sp:parameters/sp:parameter", NS)}
        self.assertEqual(params, {"version": "true"})

        arches = {inc.attrib["path"] for inc in root.findall("./sp:zip-file/sp:directory-set/sp:include", NS)}
        self.assertEqual(arches, {"x86_64", "aarch64"})

        pe_set = root.find("./sp:zip-file/sp:directory-set/sp:for-each/sp:pe-file-set", NS)
        self.assertIsNotNone(pe_set)
        self.assertEqual(pe_set.attrib.get("product-name"), "RAWmakase")
        self.assertEqual(pe_set.attrib.get("product-version"), "${version}")

        includes = {inc.attrib["path"]: inc.attrib for inc in pe_set.findall("./sp:include", NS)}
        self.assertIn("rawmakase.exe", includes)
        self.assertNotIn("unins000.exe", includes)
        for optional_ext in (
            "rawmakase-mcp.exe",
            "rawmakase-midi.exe",
            "rawmakase-ai-masks.exe",
            "rawmakase-s3-upload.exe",
        ):
            self.assertIn(optional_ext, includes)
            self.assertEqual(includes[optional_ext].get("min-matches"), "0")
            self.assertEqual(includes[optional_ext].get("max-matches"), "1")
        for forbidden in ("onnxruntime.dll", "dxcompiler.dll"):
            self.assertNotIn(forbidden, xml_path.read_text(encoding="utf-8").split("-->", 1)[-1])

        self.assertIsNotNone(pe_set.find("./sp:for-each/sp:authenticode-sign", NS))

        unins = root.find("./sp:zip-file/sp:directory-set/sp:for-each/sp:pe-file[@path='unins000.exe']", NS)
        self.assertIsNotNone(unins)
        self.assertIsNotNone(unins.find("./sp:authenticode-sign", NS))

    def test_windows_installers_config_enforces_metadata_and_both_arches(self):
        xml_path = SIGNPATH_DIR / "windows-installers.xml"
        root = ET.parse(xml_path).getroot()
        pe_set = root.find("./sp:zip-file/sp:pe-file-set", NS)
        self.assertIsNotNone(pe_set)
        self.assertEqual(pe_set.attrib.get("product-name"), "RAWmakase")
        self.assertEqual(pe_set.attrib.get("product-version"), "${version}")
        includes = {inc.attrib["path"] for inc in pe_set.findall("./sp:include", NS)}
        self.assertEqual(
            includes,
            {
                "rawmakase-v${version}-x86_64-pc-windows-msvc-setup.exe",
                "rawmakase-v${version}-aarch64-pc-windows-msvc-setup.exe",
            },
        )
        self.assertIsNotNone(pe_set.find("./sp:for-each/sp:authenticode-sign", NS))


class InnoSetupConfigTests(unittest.TestCase):
    def test_iss_keeps_appid_sets_version_info_and_gates_signed_uninstaller(self):
        iss = ISS.read_text(encoding="utf-8")
        self.assertIn("AppId={{5A5F453A-1183-4E22-8B9C-B35362EB39FB}", iss)
        self.assertIn("VersionInfoProductName={#AppName}", iss)
        self.assertIn("VersionInfoProductTextVersion={#Version}", iss)
        self.assertIn("#ifdef SignedUninstallerDir\nSignedUninstaller=yes\nSignedUninstallerDir={#SignedUninstallerDir}\n#endif", iss)


class TrimPeVersionTests(unittest.TestCase):
    def test_trims_padded_strings_in_place_for_pe32_and_pe64_preserving_overlay(self):
        overlay = b"INNO_SETUP_COMPRESSED_PAYLOAD_1234567890"
        for pe64 in (False, True):
            with self.subTest(pe64=pe64), tempfile.TemporaryDirectory() as td:
                pe_path = Path(td) / "setup.exe"
                raw = build_synthetic_pe(
                    {
                        "ProductName": "RAWmakase".ljust(60),
                        "ProductVersion": "0.14.0".ljust(50),
                        "CompanyName": "pch".ljust(60),
                        "Comments": "This installation was built with Inno Setup.",
                    },
                    pe64=pe64,
                    overlay=overlay,
                )
                pe_path.write_bytes(raw)
                trimmed = trim_pe_version.trim_pe_file(pe_path)
                self.assertEqual(
                    trimmed,
                    {
                        "ProductName": "RAWmakase",
                        "ProductVersion": "0.14.0",
                        "CompanyName": "pch",
                    },
                )
                after = pe_path.read_bytes()
                self.assertEqual(len(after), len(raw))
                self.assertTrue(after.endswith(overlay))
                # Running a second time is a no-op.
                self.assertEqual(trim_pe_version.trim_pe_file(pe_path), {})
                # PE checksum matches CheckSumMappedFile.
                pe_off = struct.unpack_from("<I", after, 0x3C)[0]
                checksum_off = pe_off + 24 + 64
                stored = struct.unpack_from("<I", after, checksum_off)[0]
                self.assertEqual(stored, trim_pe_version.pe_checksum(bytearray(after), checksum_off))

    def test_refuses_already_signed_pe(self):
        with tempfile.TemporaryDirectory() as td:
            pe_path = Path(td) / "signed.exe"
            pe_path.write_bytes(build_synthetic_pe({"ProductName": "RAWmakase".ljust(60)}, signed=True))
            with self.assertRaisesRegex(ValueError, "already Authenticode-signed"):
                trim_pe_version.trim_pe_file(pe_path)


class PolicyAndAttributionTests(unittest.TestCase):
    def test_required_signpath_attribution_and_policy_links_exist(self):
        policy = POLICY.read_text(encoding="utf-8")
        self.assertIn(
            "Free code signing provided by [SignPath.io](https://about.signpath.io), certificate by [SignPath Foundation](https://signpath.org)",
            policy,
        )
        self.assertIn("no telemetry, analytics, usage tracking, or automatic crash reports", policy)
        self.assertIn("OpenStreetMap", policy)
        self.assertIn("Lensfun", policy)
        self.assertIn("onnxruntime.dll", policy)
        self.assertIn("dxcompiler.dll", policy)

        readme = README.read_text(encoding="utf-8")
        self.assertIn("### Code signing policy", readme)
        self.assertIn(
            "Free code signing provided by [SignPath.io](https://about.signpath.io), certificate by [SignPath Foundation](https://signpath.org)",
            readme,
        )
        self.assertIn("CODE_SIGNING_POLICY.md", readme)

        website = WEBSITE.read_text(encoding="utf-8")
        self.assertIn("Code signing policy", website)
        self.assertIn("https://about.signpath.io", website)
        self.assertIn("https://signpath.org", website)
        self.assertIn("CODE_SIGNING_POLICY.md", website)


class WorkflowSigningLogicTests(unittest.TestCase):
    def test_jobs_tolerating_skipped_needs_include_status_check_function(self):
        for job_name in ("windows-package", "publish"):
            block = extract_job_block(job_name)
            self.assertIn("== 'skipped'", block)
            self.assertTrue(
                "!cancelled()" in block or "always()" in block,
                f"Job {job_name} checks for skipped needs without !cancelled() or always(), "
                "so GitHub Actions' implicit success() would skip it!",
            )

    def test_windows_build_artifact_upload_allows_overwrite_on_rerun(self):
        block = extract_job_block("windows-build")
        upload_section = block.split("name: windows-build-${{ matrix.target }}", 1)[1]
        self.assertIn("overwrite: true", upload_section)

    def run_signing_mode(self, enabled, event_name, publish, sign_windows_input):
        script = extract_workflow_step_script("prepare", "Determine Windows signing mode")
        with tempfile.TemporaryDirectory() as td:
            gh_out = Path(td) / "github_output"
            gh_out.write_text("", encoding="utf-8")
            env = dict(
                os.environ,
                GITHUB_OUTPUT=str(gh_out),
                SIGNPATH_ENABLED=enabled,
                EVENT_NAME=event_name,
                PUBLISH=publish,
                SIGN_WINDOWS_INPUT=sign_windows_input,
            )
            res = subprocess.run(["bash", "-euo", "pipefail", "-c", script], env=env, text=True, capture_output=True)
            self.assertEqual(res.returncode, 0, res.stderr)
            return gh_out.read_text(encoding="utf-8").strip()

    def test_signing_mode_matrix(self):
        # Unsigned by default when SIGNPATH_ENABLED is unset or false.
        self.assertEqual(self.run_signing_mode("", "push", "", ""), "sign_windows=false")
        self.assertEqual(self.run_signing_mode("false", "push", "", ""), "sign_windows=false")
        self.assertEqual(self.run_signing_mode("false", "workflow_dispatch", "true", "true"), "sign_windows=false")
        # Enabled on tag pushes, publish rebuilds, and explicit signing rehearsals.
        self.assertEqual(self.run_signing_mode("true", "push", "", ""), "sign_windows=true")
        self.assertEqual(self.run_signing_mode("true", "workflow_dispatch", "true", "false"), "sign_windows=true")
        self.assertEqual(self.run_signing_mode("true", "workflow_dispatch", "false", "true"), "sign_windows=true")
        # Dry-run rehearsals stay unsigned unless sign_windows is opted in.
        self.assertEqual(self.run_signing_mode("true", "workflow_dispatch", "false", "false"), "sign_windows=false")

    def test_stage_self_authored_executables_excludes_dlls_and_renames_uninstaller(self):
        script = extract_workflow_step_script("windows-sign-binaries", "Stage self-authored executables for SignPath")
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            gh_out = root / "github_output"
            gh_out.write_text("", encoding="utf-8")
            for arch in ("x86_64", "aarch64"):
                base = root / "inputs" / arch
                (base / "windows").mkdir(parents=True)
                (base / "uninstaller").mkdir(parents=True)
                for exe in (
                    "rawmakase.exe",
                    "rawmakase-mcp.exe",
                    "rawmakase-midi.exe",
                    "rawmakase-ai-masks.exe",
                    "rawmakase-s3-upload.exe",
                ):
                    (base / "windows" / exe).write_bytes(b"MZ" + exe.encode())
                # Third-party Microsoft DLLs must never enter to-sign/.
                (base / "windows" / "onnxruntime.dll").write_bytes(b"MZort")
                (base / "windows" / "dxcompiler.dll").write_bytes(b"MZdxc")
                (base / "uninstaller" / "uninst-6.4.3-abcdef1234.e32").write_bytes(b"MZuninst")
                meta = {
                    "windows": True,
                    "arch": arch,
                    "target": "windows-amd64" if arch == "x86_64" else "windows-arm64",
                    "mcp": True,
                    "midi": True,
                    "ai_masks": True,
                    "s3": True,
                    "uninstaller_file": "uninst-6.4.3-abcdef1234.e32",
                }
                (base / "build-meta.json").write_text(json.dumps(meta), encoding="utf-8")

            env = dict(os.environ, GITHUB_OUTPUT=str(gh_out))
            res = subprocess.run(["bash", "-euo", "pipefail", "-c", script], cwd=root, env=env, text=True, capture_output=True)
            self.assertEqual(res.returncode, 0, res.stdout + res.stderr)
            self.assertEqual(gh_out.read_text(encoding="utf-8").strip(), "has_binaries=true")
            staged = sorted(str(p.relative_to(root / "to-sign")) for p in (root / "to-sign").rglob("*") if p.is_file())
            expected = sorted(
                f"{arch}/{name}"
                for arch in ("x86_64", "aarch64")
                for name in (
                    "rawmakase.exe",
                    "rawmakase-mcp.exe",
                    "rawmakase-midi.exe",
                    "rawmakase-ai-masks.exe",
                    "rawmakase-s3-upload.exe",
                    "unins000.exe",
                )
            )
            self.assertEqual(staged, expected)

    def test_stage_skips_cleanly_for_pre_windows_tags(self):
        script = extract_workflow_step_script("windows-sign-binaries", "Stage self-authored executables for SignPath")
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            gh_out = root / "github_output"
            gh_out.write_text("", encoding="utf-8")
            for arch in ("x86_64", "aarch64"):
                base = root / "inputs" / arch
                base.mkdir(parents=True)
                (base / "build-meta.json").write_text(json.dumps({"windows": False}), encoding="utf-8")
            env = dict(os.environ, GITHUB_OUTPUT=str(gh_out))
            res = subprocess.run(["bash", "-euo", "pipefail", "-c", script], cwd=root, env=env, text=True, capture_output=True)
            self.assertEqual(res.returncode, 0, res.stdout + res.stderr)
            self.assertEqual(gh_out.read_text(encoding="utf-8").strip(), "has_binaries=false")
            self.assertFalse((root / "to-sign").exists())


if __name__ == "__main__":
    unittest.main()
