"""Unit tests for packaging/linux/bundle_cli.py."""
from pathlib import Path
import struct
import sys
import tempfile
import unittest
from unittest import mock

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "packaging/linux"))

import bundle_cli


def fake_elf(machine):
    """Minimal 64-bit little-endian ELF header with the given e_machine."""
    header = bytearray(64)
    header[0:4] = b"\x7fELF"
    header[4] = 2  # 64-bit
    header[5] = 1  # little-endian
    struct.pack_into("<H", header, 18, machine)
    return bytes(header)


class BundleCliTests(unittest.TestCase):
    def test_parse_version_orders_numerically(self):
        self.assertLess(bundle_cli.parse_version("2.2.5"), bundle_cli.parse_version("2.14"))
        self.assertLess(bundle_cli.parse_version("2.34"), bundle_cli.parse_version("2.35"))
        self.assertLess(bundle_cli.parse_version("3.4.9"), bundle_cli.parse_version("3.4.22"))
        with self.assertRaises(ValueError):
            bundle_cli.parse_version("2.34a")

    def test_symbol_versions_accepts_glibc_2_34_and_rejects_2_35(self):
        ok_output = """
DYNAMIC SYMBOL TABLE:
0000000000000000      DF *UND*\t0000000000000000 (GLIBC_2.34) __libc_start_main
0000000000000000      DF *UND*\t0000000000000000 (GLIBC_2.2.5) malloc
0000000000000000      DF *UND*\t0000000000000000  GLIBC_2.27  glob64
0000000000000000      DF *UND*\t0000000000000000 (GCC_3.0)    _Unwind_Resume
"""
        summary = bundle_cli.check_symbol_versions(
            Path("rawmakase-cli"), {"GLIBC": "2.34"}, output=ok_output
        )
        self.assertEqual(summary, ["GLIBC_2.34"])

        bad_output = ok_output + (
            "0000000000000000      DF *UND*\t0000000000000000 (GLIBC_2.35) epoll_pwait2\n"
        )
        with self.assertRaises(SystemExit) as ctx:
            bundle_cli.check_symbol_versions(
                Path("rawmakase-cli"), {"GLIBC": "2.34"}, output=bad_output
            )
        self.assertIn("GLIBC > 2.34", str(ctx.exception))
        self.assertIn("epoll_pwait2", str(ctx.exception))

    def test_symbol_versions_rejects_missing_glibc_symbols(self):
        with self.assertRaises(SystemExit) as ctx:
            bundle_cli.check_symbol_versions(
                Path("rawmakase-cli"), {"GLIBC": "2.34"}, output="DYNAMIC SYMBOL TABLE:\n"
            )
        self.assertIn("no GLIBC symbol versions", str(ctx.exception))

    def test_symbol_versions_checks_ort_glibcxx_ceiling(self):
        ort_output = """
0000000000000000      DF *UND*\t0000000000000000 (GLIBC_2.27) log2f
0000000000000000      DF *UND*\t0000000000000000 (GLIBCXX_3.4.22) _ZNSt6thread
0000000000000000      DF *UND*\t0000000000000000 (CXXABI_1.3.11) __cxa_init_primary_exception
"""
        summary = bundle_cli.check_symbol_versions(
            Path("libonnxruntime.so"),
            {"GLIBC": "2.34", "GLIBCXX": "3.4.29", "CXXABI": "1.3.13"},
            output=ort_output,
        )
        self.assertEqual(summary, ["GLIBC_2.27", "GLIBCXX_3.4.22", "CXXABI_1.3.11"])

        too_new = ort_output + (
            "0000000000000000      DF *UND*\t0000000000000000 (GLIBCXX_3.4.32) _ZSt21\n"
        )
        with self.assertRaises(SystemExit) as ctx:
            bundle_cli.check_symbol_versions(
                Path("libonnxruntime.so"),
                {"GLIBC": "2.34", "GLIBCXX": "3.4.29", "CXXABI": "1.3.13"},
                output=too_new,
            )
        self.assertIn("GLIBCXX > 3.4.29", str(ctx.exception))

    def test_check_libraries_enforces_headless_baseline(self):
        minimal = """
\tlinux-vdso.so.1 (0x00007fff00000000)
\tlibgcc_s.so.1 => /lib64/libgcc_s.so.1 (0x00007f0000000000)
\tlibm.so.6 => /lib64/libm.so.6 (0x00007f0000000000)
\tlibc.so.6 => /lib64/libc.so.6 (0x00007f0000000000)
\t/lib64/ld-linux-x86-64.so.2 (0x00007f0000000000)
"""
        bundle_cli.check_libraries(Path("rawmakase-cli"), bundle_cli.CLI_SYSTEM, listing=minimal)

        with_gui = minimal + "\tlibwayland-client.so.0 => /lib64/libwayland-client.so.0 (0x0)\n"
        with self.assertRaises(SystemExit) as ctx:
            bundle_cli.check_libraries(
                Path("rawmakase-cli"), bundle_cli.CLI_SYSTEM, listing=with_gui
            )
        self.assertIn("libwayland-client.so.0", str(ctx.exception))

        with_sqlite = minimal + "\tlibsqlite3.so.0 => /lib64/libsqlite3.so.0 (0x0)\n"
        with self.assertRaises(SystemExit) as ctx:
            bundle_cli.check_libraries(
                Path("rawmakase-cli"), bundle_cli.CLI_SYSTEM, listing=with_sqlite
            )
        self.assertIn("libsqlite3.so.0", str(ctx.exception))

        with_stdcxx = minimal + "\tlibstdc++.so.6 => /lib64/libstdc++.so.6 (0x0)\n"
        with self.assertRaises(SystemExit):
            bundle_cli.check_libraries(
                Path("rawmakase-cli"), bundle_cli.CLI_SYSTEM, listing=with_stdcxx
            )
        # ONNX Runtime is allowed to link libstdc++.
        bundle_cli.check_libraries(
            Path("libonnxruntime.so"), bundle_cli.RUNTIME_SYSTEM, listing=with_stdcxx
        )

    def test_check_libraries_rejects_unresolved(self):
        missing = "\tlibfoo.so.1 => not found\n"
        with self.assertRaises(SystemExit) as ctx:
            bundle_cli.check_libraries(Path("rawmakase-cli"), bundle_cli.CLI_SYSTEM, listing=missing)
        self.assertIn("unresolved", str(ctx.exception))

    def test_check_elf_rejects_wrong_architecture(self):
        with tempfile.TemporaryDirectory() as tmp:
            arm_bin = Path(tmp) / "rawmakase-cli"
            arm_bin.write_bytes(fake_elf(183))  # aarch64
            with self.assertRaises(SystemExit) as ctx:
                bundle_cli.check_elf(arm_bin, "x86_64", bundle_cli.CLI_SYSTEM, {"GLIBC": "2.34"})
            self.assertIn("aarch64", str(ctx.exception))

    def test_main_stages_expected_layout(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)
            fake_bin = tmp_path / "rawmakase-cli"
            fake_bin.write_bytes(fake_elf(62))  # x86_64
            fake_ort = tmp_path / "libonnxruntime.so"
            fake_ort.write_bytes(fake_elf(62))
            stage = tmp_path / "out"

            def fake_fetch(plat, arch, output, notices):
                self.assertEqual((plat, arch), ("linux", "x86_64"))
                target = output / "libonnxruntime.so"
                target.write_bytes(fake_ort.read_bytes())
                (notices / "onnxruntime-LICENSE").write_text("MIT\n")
                (notices / "onnxruntime-ThirdPartyNotices.txt").write_text("notices\n")
                return target

            with (
                mock.patch.object(bundle_cli.onnxruntime, "fetch", side_effect=fake_fetch),
                mock.patch.object(bundle_cli, "check_libraries"),
                mock.patch.object(bundle_cli, "check_symbol_versions", return_value=["GLIBC_2.34"]),
                mock.patch.object(sys, "argv", ["bundle_cli.py", str(fake_bin), str(stage), "--arch", "x86_64"]),
            ):
                bundle_cli.main()

            self.assertTrue((stage / "rawmakase-cli").is_file())
            self.assertTrue((stage / "libonnxruntime.so").is_file())
            self.assertTrue((stage / "LICENSE").is_file())
            for notice in (
                "Adobe-DNG-SDK.txt",
                "Compact-ICC-Profiles-CC0.txt",
                "Lensfun-database-CC-BY-SA-3.0.txt",
                "onnxruntime-LICENSE",
                "onnxruntime-ThirdPartyNotices.txt",
            ):
                self.assertTrue((stage / "licenses" / notice).is_file(), notice)

    def test_verify_cli_parses_options_without_version(self):
        import subprocess
        script = ROOT / "packaging/linux/verify-cli.sh"
        # Passing a `--*` option as $2 (omitting EXPECTED_VERSION) must be
        # parsed by the option loop rather than consumed as expected_version.
        missing_arg = subprocess.run(
            ["bash", str(script), "/nonexistent/archive.tar.gz", "--model-dir"],
            capture_output=True,
            text=True,
        )
        self.assertEqual(missing_arg.returncode, 2)
        self.assertIn("--model-dir requires a directory path", missing_arg.stderr)

        bogus = subprocess.run(
            ["bash", str(script), "/nonexistent/archive.tar.gz", "--bogus"],
            capture_output=True,
            text=True,
        )
        self.assertEqual(bogus.returncode, 2)
        self.assertIn("unknown option: --bogus", bogus.stderr)


if __name__ == "__main__":
    unittest.main()
