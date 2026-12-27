"""Tests of scripts/deps.py's bidirectional closure ratchet inside `src/app/`."""
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import deps  # noqa: E402


class StripTests(unittest.TestCase):
    def test_multiline_string_continuation_preserves_braces(self):
        code = 'fn f() {\n    let s = "hello \\\n world";\n}\n'
        stripped = deps.strip_comments_and_literals(code)
        self.assertEqual(stripped.count("{"), 1)
        self.assertEqual(stripped.count("}"), 1)
        self.assertEqual(stripped.count("\n"), code.count("\n"))

    def test_nested_block_comments_and_raw_strings(self):
        code = '/* outer /* inner { */ still comment } */ fn f() { let _ = r#"}"#; let _ = \'}\'; }\n'
        stripped = deps.strip_comments_and_literals(code)
        self.assertEqual(stripped.count("{"), 1)
        self.assertEqual(stripped.count("}"), 1)


class AppCoreRatchetTests(unittest.TestCase):
    def run_check(self, files, listed):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            src = root / "src"
            for rel, content in files.items():
                path = root / rel
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text(content, encoding="utf-8")
            list_path = root / "deps-app-core.txt"
            list_path.write_text("\n".join(listed) + "\n", encoding="utf-8")
            deps._RAW_CACHE.clear()
            deps._STRIPPED_CACHE.clear()
            errors, count = deps.check_app_core(
                root=root, src=src, list_path=list_path, report_errors=False
            )
            return errors, count

    def test_clean_listed_files_and_pub_in_app_and_fastframe_update_pass(self):
        errors, count = self.run_check(
            {
                "src/app/mod.rs": "mod core_a;\nmod core_b;\nmod ui;\n",
                "src/app/core_a.rs": (
                    "use fastframe_update::Release;\n"
                    "pub(in crate::app) struct Alpha(pub u32);\n"
                    "impl Alpha { pub(in crate::app) fn get(&self) -> u32 { self.0 } }\n"
                    "#[cfg(test)]\nmod tests {\n    use super::Alpha;\n    #[test] fn ok() { let _ = Alpha(1); }\n}\n"
                ),
                "src/app/core_b.rs": (
                    "use crate::app::core_a::Alpha;\n"
                    "pub(in crate::app) fn twice(a: Alpha) -> u32 { a.get() * 2 }\n"
                ),
                "src/app/ui.rs": (
                    "use crate::app::core_a::Alpha;\n"
                    "pub(in crate::app) trait Draw { fn draw(&self); }\n"
                    "impl Draw for Alpha { fn draw(&self) {} }\n"
                ),
            },
            ["src/app/core_a.rs", "src/app/core_b.rs"],
        )
        self.assertEqual(errors, [])
        self.assertEqual(count, 2)

    def test_listed_cannot_import_unlisted_via_use_or_inline_or_super(self):
        errors, _ = self.run_check(
            {
                "src/app/mod.rs": "mod core_a;\nmod ui;\n",
                "src/app/ui.rs": "pub struct Widget;\n",
                "src/app/core_a.rs": (
                    "use crate::app::ui::Widget;\n"
                    "fn f() { let _ = crate::app::ui::Widget; let _ = super::ui::Widget; }\n"
                ),
            },
            ["src/app/core_a.rs"],
        )
        self.assertEqual(len(errors), 3, errors)

    def test_listed_inline_cfg_test_is_scanned(self):
        errors, _ = self.run_check(
            {
                "src/app/mod.rs": "mod core_a;\nmod ui;\n",
                "src/app/ui.rs": "pub struct Editor;\n",
                "src/app/core_a.rs": (
                    "pub struct Clean;\n"
                    "#[cfg(test)]\n"
                    "mod tests {\n"
                    "    use eframe::egui;\n"
                    "    use crate::app::ui::Editor;\n"
                    "}\n"
                ),
            },
            ["src/app/core_a.rs"],
        )
        self.assertTrue(any("eframe" in e for e in errors), errors)
        self.assertTrue(any("src/app/ui.rs" in e for e in errors), errors)

    def test_listed_out_of_line_test_file_and_path_attr_are_scanned(self):
        errors, _ = self.run_check(
            {
                "src/app/mod.rs": "mod core_a;\nmod ui;\n",
                "src/app/ui.rs": "pub struct Editor;\n",
                "src/app/core_a.rs": (
                    "pub struct Clean;\n"
                    "#[cfg(test)]\n"
                    "mod tests;\n"
                    "#[path = \"core_a_editor_tests.rs\"]\n"
                    "#[cfg(test)]\n"
                    "mod editor_tests;\n"
                ),
                "src/app/core_a/tests.rs": "fn t() { let _ = egui::Pos2::ZERO; }\n",
                "src/app/core_a_editor_tests.rs": "use crate::app::ui::Editor;\n",
            },
            ["src/app/core_a.rs"],
        )
        self.assertTrue(any("core_a/tests.rs" in e and "egui" in e for e in errors), errors)
        self.assertTrue(any("core_a_editor_tests.rs" in e and "src/app/ui.rs" in e for e in errors), errors)

    def test_forbidden_gui_fastframe_crates_and_window_platform_rejected(self):
        errors, _ = self.run_check(
            {
                "src/app/mod.rs": "mod core_a;\n",
                "src/app/core_a.rs": (
                    "use fastframe_theme::Palette;\n"
                    "use fastframe_fonts::Font;\n"
                    "use rfd::FileDialog;\n"
                    "use winit::window::Window;\n"
                    "use crate::window_platform::quit;\n"
                ),
            },
            ["src/app/core_a.rs"],
        )
        for name in ("fastframe_theme", "fastframe_fonts", "rfd", "winit", "window_platform"):
            self.assertTrue(any(name in e for e in errors), f"missing {name} in {errors}")

    def test_unlisted_cannot_inherent_impl_or_foreign_trait_impl_listed_type(self):
        errors, _ = self.run_check(
            {
                "src/app/mod.rs": "mod core_a;\nmod reexport;\nmod ui;\n",
                "src/app/core_a.rs": "pub struct State;\npub trait CoreTrait {}\n",
                "src/app/reexport.rs": "pub use crate::app::core_a::State;\n",
                "src/app/ui.rs": (
                    "use crate::app::reexport::State;\n"
                    "use crate::app::core_a::CoreTrait;\n"
                    "impl State { fn bad(&self) {} }\n"
                    "impl std::fmt::Display for State { fn fmt(&self, _: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { Ok(()) } }\n"
                    "impl CoreTrait for State {}\n"
                ),
            },
            ["src/app/core_a.rs"],
        )
        self.assertEqual(len(errors), 3, errors)
        for e in errors:
            self.assertIn("src/app/core_a.rs", e)

    def test_listed_cannot_declare_unlisted_submodule(self):
        errors, _ = self.run_check(
            {
                "src/app/mod.rs": "mod sub;\n",
                "src/app/sub/mod.rs": "mod child;\n",
                "src/app/sub/child.rs": "pub struct X;\n",
            },
            ["src/app/sub/mod.rs"],
        )
        self.assertTrue(any("unlisted submodule src/app/sub/child.rs" in e for e in errors), errors)

    def test_listing_a_test_file_directly_is_rejected(self):
        errors, _ = self.run_check(
            {
                "src/app/mod.rs": "mod core_a;\n",
                "src/app/core_a.rs": "#[cfg(test)]\nmod tests;\n",
                "src/app/core_a/tests.rs": "#[test] fn ok() {}\n",
            },
            ["src/app/core_a.rs", "src/app/core_a/tests.rs"],
        )
        self.assertTrue(any("#[cfg(test)] file" in e for e in errors), errors)

    def test_listed_glob_super_import_from_unlisted_parent_is_rejected(self):
        errors, _ = self.run_check(
            {
                "src/app/mod.rs": "mod sub;\n",
                "src/app/sub/mod.rs": "mod core_a;\npub struct Parent;\n",
                "src/app/sub/core_a.rs": "use super::*;\n",
            },
            ["src/app/sub/core_a.rs"],
        )
        self.assertTrue(any("src/app/sub/mod.rs" in e for e in errors), errors)

    def test_unlisted_qualified_impl_of_listed_type_is_rejected(self):
        errors, _ = self.run_check(
            {
                "src/app/mod.rs": "mod core_a;\nmod ui;\n",
                "src/app/core_a.rs": "pub struct State;\n",
                "src/app/ui.rs": "impl crate::app::core_a::State { fn bad(&self) {} }\n",
            },
            ["src/app/core_a.rs"],
        )
        self.assertEqual(len(errors), 1, errors)
        self.assertIn("src/app/core_a.rs", errors[0])

    def test_window_free_root_modules_reject_gui_crates(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            src = root / "src"
            src.mkdir(parents=True)
            (src / "catalog_command.rs").write_text(
                "fn f() { let _ = fastframe_fonts::system::font_directories(); }\n",
                encoding="utf-8",
            )
            deps._RAW_CACHE.clear()
            deps._STRIPPED_CACHE.clear()
            errors = deps.check_window_free_modules(root=root, src=src, report_errors=False)
            self.assertEqual(len(errors), 1, errors)
            self.assertIn("fastframe_fonts", errors[0])

    def test_app_crate_rejects_gui_window_platform_and_session_catalog(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            app_src = root / "crates" / "rawmakase-app" / "src"
            app_src.mkdir(parents=True)
            (app_src / "bad.rs").write_text(
                "use eframe::egui;\n"
                "use rawmakase_core::Context;\n"
                "use rawmakase_cli::render_command::Options;\n"
                "fn f() { let _ = crate::window_platform::wayland_in; }\n",
                encoding="utf-8",
            )
            (app_src / "session.rs").write_text(
                "use rawmakase_catalog::catalog::Opener;\n",
                encoding="utf-8",
            )
            deps._RAW_CACHE.clear()
            deps._STRIPPED_CACHE.clear()
            errors = deps.check_app_crate(root=root, report_errors=False)
            self.assertTrue(any("eframe" in e for e in errors), errors)
            self.assertTrue(any("rawmakase_core" in e for e in errors), errors)
            self.assertTrue(any("rawmakase_cli::render_command" in e for e in errors), errors)
            self.assertTrue(any("window_platform" in e for e in errors), errors)
            self.assertTrue(any("rawmakase_catalog" in e for e in errors), errors)

    def test_app_crate_enforces_module_layering_and_closures(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            app_src = root / "crates" / "rawmakase-app" / "src"
            scripts = root / "scripts"
            app_src.mkdir(parents=True)
            scripts.mkdir(parents=True)
            (app_src / "lib.rs").write_text(
                "pub use rawmakase_catalog::catalog;\n"
                "pub mod app;\n"
                "pub mod platform;\n"
                "pub mod session;\n",
                encoding="utf-8",
            )
            (app_src / "app.rs").write_text("use crate::platform;\n", encoding="utf-8")
            (app_src / "platform.rs").write_text("use crate::app;\n", encoding="utf-8")
            (app_src / "session.rs").write_text("use crate::catalog::PhotoId;\n", encoding="utf-8")
            (scripts / "deps-app-allowed.txt").write_text("app -> platform\n", encoding="utf-8")
            (scripts / "deps-app-closures.txt").write_text(
                "platform never app\nsession never catalog\n",
                encoding="utf-8",
            )
            deps._RAW_CACHE.clear()
            deps._STRIPPED_CACHE.clear()
            errors = deps.check_app_crate(root=root, report_errors=False)
            self.assertTrue(any("platform -> app" in e for e in errors), errors)
            self.assertTrue(any("cycle between app, platform" in e for e in errors), errors)
            self.assertTrue(any("platform must not reach app" in e for e in errors), errors)
            self.assertTrue(any("session must not reach catalog" in e for e in errors), errors)

    def test_app_crate_fails_closed_when_rule_files_are_missing(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            app_src = root / "crates" / "rawmakase-app" / "src"
            app_src.mkdir(parents=True)
            (app_src / "lib.rs").write_text("pub mod session;\n", encoding="utf-8")
            (app_src / "session.rs").write_text("", encoding="utf-8")
            deps._RAW_CACHE.clear()
            deps._STRIPPED_CACHE.clear()
            errors = deps.check_app_crate(root=root, report_errors=False)
            self.assertTrue(any("deps-app-allowed.txt" in e for e in errors), errors)
            self.assertTrue(any("deps-app-closures.txt" in e for e in errors), errors)

    def test_catalog_free_root_modules_reject_direct_catalog_crate_paths(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            src = root / "src"
            src.mkdir(parents=True)
            (src / "denoise_command.rs").write_text(
                "use rawmakase_catalog::catalog::Opener;\n",
                encoding="utf-8",
            )
            deps._RAW_CACHE.clear()
            deps._STRIPPED_CACHE.clear()
            errors = deps.check_window_free_modules(root=root, src=src, report_errors=False)
            self.assertEqual(len(errors), 1, errors)
            self.assertIn("rawmakase_catalog", errors[0])

    def test_unlisted_impl_through_glob_private_import_is_rejected(self):
        errors, _ = self.run_check(
            {
                "src/app/mod.rs": "mod core_a;\nmod ui;\nuse core_a::Alpha;\n",
                "src/app/core_a.rs": "pub struct Alpha;\n",
                "src/app/ui.rs": "use super::*;\nimpl Alpha { fn bad(&self) {} }\n",
            },
            ["src/app/core_a.rs"],
        )
        self.assertEqual(len(errors), 1, errors)
        self.assertIn("src/app/core_a.rs", errors[0])

    def test_unlisted_impl_through_glob_module_path_is_rejected(self):
        errors, _ = self.run_check(
            {
                "src/app/mod.rs": "mod core_a;\nmod ui;\n",
                "src/app/core_a.rs": "pub struct Alpha;\n",
                "src/app/ui.rs": "use super::*;\nimpl core_a::Alpha { fn bad(&self) {} }\n",
            },
            ["src/app/core_a.rs"],
        )
        self.assertEqual(len(errors), 1, errors)
        self.assertIn("src/app/core_a.rs", errors[0])

    def test_unlisted_impl_through_type_alias_is_rejected(self):
        errors, _ = self.run_check(
            {
                "src/app/mod.rs": "mod core_a;\nmod ui;\n",
                "src/app/core_a.rs": "pub struct Alpha;\n",
                "src/app/ui.rs": "type Alias = crate::app::core_a::Alpha;\nimpl Alias { fn bad(&self) {} }\n",
            },
            ["src/app/core_a.rs"],
        )
        self.assertEqual(len(errors), 1, errors)
        self.assertIn("src/app/core_a.rs", errors[0])

    def test_unlisted_impl_for_dyn_listed_trait_is_rejected(self):
        errors, _ = self.run_check(
            {
                "src/app/mod.rs": "mod core_a;\nmod ui;\n",
                "src/app/core_a.rs": "pub trait ListedTrait {}\n",
                "src/app/ui.rs": "use crate::app::core_a::ListedTrait;\nimpl dyn ListedTrait { fn bad(&self) {} }\n",
            },
            ["src/app/core_a.rs"],
        )
        self.assertEqual(len(errors), 1, errors)
        self.assertIn("src/app/core_a.rs", errors[0])

    def test_unlisted_foreign_trait_impl_for_box_of_listed_type_is_rejected(self):
        errors, _ = self.run_check(
            {
                "src/app/mod.rs": "mod core_a;\nmod ui;\n",
                "src/app/core_a.rs": "pub struct Alpha;\n",
                "src/app/ui.rs": "use crate::app::core_a::Alpha;\nimpl std::fmt::Debug for Box<Alpha> {}\n",
            },
            ["src/app/core_a.rs"],
        )
        self.assertEqual(len(errors), 1, errors)
        self.assertIn("orphan-rule", errors[0])

    def test_listed_file_crate_alias_bypass_is_rejected(self):
        errors, _ = self.run_check(
            {
                "src/app/mod.rs": "mod core_a;\nmod ui;\n",
                "src/app/ui.rs": "pub struct Ui;\n",
                "src/app/core_a.rs": (
                    "use crate as root;\n"
                    "use root::window_platform::bad_use;\n"
                    "use root::app::ui::Ui;\n"
                    "fn f() { root::window_platform::bad(); }\n"
                ),
            },
            ["src/app/core_a.rs"],
        )
        self.assertEqual(len(errors), 3, errors)
        self.assertTrue(any("window_platform" in e for e in errors), errors)
        self.assertTrue(any("src/app/ui.rs" in e for e in errors), errors)

    def test_unlisted_impl_via_crate_alias_use_is_rejected(self):
        errors, _ = self.run_check(
            {
                "src/app/mod.rs": "mod core_a;\nmod ui;\n",
                "src/app/core_a.rs": "pub struct Alpha;\n",
                "src/app/ui.rs": (
                    "use crate as root;\n"
                    "use root::app::core_a::Alpha;\n"
                    "impl Alpha { fn bad(&self) {} }\n"
                ),
            },
            ["src/app/core_a.rs"],
        )
        self.assertEqual(len(errors), 1, errors)
        self.assertIn("src/app/core_a.rs", errors[0])

    def test_unlisted_impl_through_absolute_ancestor_glob_is_rejected(self):
        errors, _ = self.run_check(
            {
                "src/app/mod.rs": "mod core_a;\nmod ui;\nuse core_a::Alpha;\n",
                "src/app/core_a.rs": "pub struct Alpha;\n",
                "src/app/ui.rs": "use crate::app::*;\nimpl Alpha { fn bad(&self) {} }\n",
            },
            ["src/app/core_a.rs"],
        )
        self.assertEqual(len(errors), 1, errors)
        self.assertIn("src/app/core_a.rs", errors[0])

    def test_unlisted_impl_through_inline_module_type_alias_is_rejected(self):
        errors, _ = self.run_check(
            {
                "src/app/mod.rs": "mod core_a;\nmod ui;\n",
                "src/app/core_a.rs": "pub struct Alpha;\n",
                "src/app/ui.rs": (
                    "mod inner { pub type Alias = crate::app::core_a::Alpha; }\n"
                    "impl inner::Alias { fn bad(&self) {} }\n"
                ),
            },
            ["src/app/core_a.rs"],
        )
        self.assertEqual(len(errors), 1, errors)
        self.assertIn("src/app/core_a.rs", errors[0])

    def test_items_mods_and_super_paths_after_closed_inline_module_are_checked(self):
        errors, _ = self.run_check(
            {
                "src/app/mod.rs": "mod core_a;\nmod ui;\n",
                "src/app/core_a/mod.rs": (
                    "mod helper { pub struct Inner; }\n"
                    "mod child;\n"
                    "use super::ui::Editor;\n"
                    "pub struct State;\n"
                ),
                "src/app/core_a/child.rs": "pub struct Child;\n",
                "src/app/ui.rs": (
                    "pub struct Editor;\n"
                    "impl crate::app::core_a::State { fn bad(&self) {} }\n"
                ),
            },
            ["src/app/core_a/mod.rs"],
        )
        self.assertEqual(len(errors), 3, errors)
        self.assertTrue(any("child.rs" in e for e in errors), errors)
        self.assertTrue(any("src/app/ui.rs" in e for e in errors), errors)
        self.assertTrue(any("State" in e or "core_a/mod.rs" in e for e in errors), errors)


if __name__ == "__main__":
    unittest.main()
