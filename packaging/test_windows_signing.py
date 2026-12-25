"""Tests for SignPath Foundation Windows code signing configuration and workflow logic."""
import json
import os
from pathlib import Path
import subprocess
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
        self.assertIn("unins000.exe", includes)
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


class PolicyAndAttributionTests(unittest.TestCase):
    def test_required_signpath_attribution_and_policy_links_exist(self):
        policy = POLICY.read_text(encoding="utf-8")
        self.assertIn(
            "Free code signing provided by [SignPath.io](https://about.signpath.io), certificate by [SignPath Foundation](https://signpath.org)",
            policy,
        )
        self.assertIn("This program will not transfer any information to other networked systems", policy)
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
