use super::*;
use crate::app::Editor;
use crate::app::preferences::session::Session;

#[test]
fn languages_are_scoped_to_the_window_and_switch_back_to_english() {
    let chinese = egui::Context::default();
    let english = egui::Context::default();
    set_language(&chinese, Language::SimplifiedChinese);
    assert_eq!(tr(&chinese, "Preferences"), "偏好设置");
    assert_eq!(tr(&english, "Preferences"), "Preferences");
    assert_eq!(
        tr(&chinese, "a user's own filename.RAW"),
        "a user's own filename.RAW"
    );
    set_language(&chinese, Language::English);
    assert_eq!(tr(&chinese, "Preferences"), "Preferences");
}

#[test]
fn old_or_unrecognised_language_preferences_keep_the_rest_of_the_session() {
    for language in [
        None,
        Some(serde_json::json!("fr")),
        Some(serde_json::json!(42)),
        Some(serde_json::json!({"zh-CN": null})),
        Some(serde_json::Value::Null),
    ] {
        let mut value =
            serde_json::json!({"confirm_quit": true, "future_preference": {"value": 9}});
        if let Some(language) = language {
            value["language"] = language;
        }
        let session: Session = serde_json::from_value(value).unwrap();
        assert_eq!(session.language, Language::English);
        assert!(session.confirm_quit);
        assert_eq!(
            serde_json::to_value(session).unwrap()["future_preference"]["value"],
            9
        );
    }
}

#[test]
fn language_survives_a_restart_without_translating_saved_panel_keys() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("session.json");
    let session: Session = serde_json::from_value(serde_json::json!({
        "language": "zh-CN",
        "collapsed": ["Basic", "Tone Curve"],
        "future_preference": {"value": 9}
    }))
    .unwrap();
    let ctx = egui::Context::default();
    let mut editor = Editor::with_context(&ctx, None, session, None);
    editor.session.set_file(Some(file.clone()));
    assert_eq!(language(&ctx), Language::SimplifiedChinese);
    editor.save_session().unwrap();
    let saved: Session = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(saved.language, Language::SimplifiedChinese);
    assert!(saved.collapsed.contains("Basic"));
    assert!(saved.collapsed.contains("Tone Curve"));
    assert_eq!(
        serde_json::to_value(&saved).unwrap()["future_preference"]["value"],
        9
    );
    let restarted = egui::Context::default();
    let _editor = Editor::with_context(&restarted, None, saved, None);
    assert_eq!(tr(&restarted, "Basic"), "基本");
}

#[test]
fn catalogue_keys_are_unique_sorted_and_translations_keep_placeholders() {
    fn placeholders(text: &str) -> Vec<&str> {
        let mut output = Vec::new();
        let mut rest = text;
        while let Some(start) = rest.find('{') {
            let end = rest[start..].find('}').expect("a closed placeholder") + start + 1;
            output.push(&rest[start..end]);
            rest = &rest[end..];
        }
        output.sort_unstable();
        output
    }
    for pair in catalogue::ZH_CN.windows(2) {
        assert!(
            pair[0].0 < pair[1].0,
            "duplicate or unordered key: {}",
            pair[1].0
        );
    }
    for (english, chinese) in catalogue::ZH_CN {
        assert!(!chinese.is_empty(), "{english}");
        assert_eq!(placeholders(english), placeholders(chinese), "{english}");
    }
}

#[test]
fn formatted_values_are_never_interpreted_as_translations_or_placeholders() {
    let text = Language::SimplifiedChinese.format(
        "{name}: {error}",
        &[
            ("{name}", "Cancel {error}.RAW".into()),
            ("{error}", "{name}".into()),
        ],
    );
    assert_eq!(text, "Cancel {error}.RAW: {name}");
}

#[test]
fn language_counts_preserve_english_plurals_and_localize_chinese_nouns() {
    for (n, english, chinese) in [
        (0, "0 photos", "0 张照片"),
        (1, "1 photo", "1 张照片"),
        (2, "2 photos", "2 张照片"),
    ] {
        assert_eq!(Language::English.plural(n, "photo", "photos"), english);
        assert_eq!(
            Language::SimplifiedChinese.plural(n, "photo", "photos"),
            chinese
        );
    }
}

#[test]
fn language_verbatim_names_remain_original_for_screen_readers() {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    set_language(&ctx, Language::SimplifiedChinese);
    let mut tree = None;
    for _ in 0..3 {
        let mut output = ctx.run_ui(Default::default(), |ui| {
            crate::app::ui::widgets::named_verbatim(ui.button("Cancel"), "Cancel");
            crate::app::ui::widgets::named(ui.button(tr(ui.ctx(), "Cancel")), "Cancel");
        });
        output.textures_delta.clear();
        tree = output.platform_output.accesskit_update;
    }
    let tree = tree.unwrap();
    for label in ["Cancel", "取消"] {
        assert!(
            tree.nodes.iter().any(|(_, n)| n.label() == Some(label)),
            "{label}"
        );
    }
}

#[test]
fn preferences_picker_switches_both_ways_and_saves_the_choice() {
    struct Page {
        ctx: egui::Context,
        editor: Editor,
        tree: Option<egui::accesskit::TreeUpdate>,
    }
    impl Page {
        fn frame(&mut self, events: Vec<egui::Event>) {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1100., 900.),
                )),
                events,
                ..Default::default()
            };
            let mut output = self
                .ctx
                .run_ui(input, |ui| self.editor.preferences_window(ui.ctx()));
            output.textures_delta.clear();
            self.tree = output.platform_output.accesskit_update;
        }
        fn click(&mut self, label: &str) {
            let tree = self.tree.as_ref().expect("accessibility enabled");
            let node = crate::app::testing::labelled(tree, label)
                .unwrap_or_else(|| panic!("no control labelled {label}"));
            let at = crate::app::testing::centre(node);
            for events in crate::app::testing::press_and_release(at) {
                self.frame(events);
            }
            self.frame(Vec::new());
        }
        fn shows(&self, label: &str) -> bool {
            crate::app::testing::labelled(self.tree.as_ref().unwrap(), label).is_some()
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("session.json");
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    ctx.all_styles_mut(|s| s.animation_time = 0.);
    let mut editor = Editor::with_context(&ctx, None, Session::default(), None);
    editor.session.set_file(Some(file.clone()));
    editor.open_preferences(crate::app::preferences::Tab::General);
    let mut page = Page {
        ctx,
        editor,
        tree: None,
    };
    for _ in 0..3 {
        page.frame(Vec::new());
    }
    let original_bounds = crate::app::testing::labelled(page.tree.as_ref().unwrap(), "Language")
        .unwrap()
        .bounds()
        .unwrap();
    page.click("Language");
    assert!(page.shows("English"));
    assert!(page.shows("简体中文"));
    page.click("简体中文");
    for _ in 0..3 {
        page.frame(Vec::new());
    }
    assert_eq!(language(&page.ctx), Language::SimplifiedChinese);
    assert!(page.shows("偏好设置"));
    assert!(page.shows("退出前询问"));
    let translated_bounds = crate::app::testing::labelled(page.tree.as_ref().unwrap(), "语言")
        .unwrap()
        .bounds()
        .unwrap();
    assert_eq!(
        original_bounds, translated_bounds,
        "changing language keeps the picker aligned"
    );
    let saved: Session = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(saved.language, Language::SimplifiedChinese);
    page.click("语言");
    page.click("English");
    for _ in 0..3 {
        page.frame(Vec::new());
    }
    assert_eq!(language(&page.ctx), Language::English);
    assert!(page.shows("Ask before quitting"));
    let saved: Session = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(saved.language, Language::English);
}

#[test]
fn shortcuts_can_be_found_in_chinese_including_a_single_character() {
    use crate::app::shell::shortcuts::{search_matches, tokens};
    let language = Language::SimplifiedChinese;
    for query in ["撤销", "撤", "销"] {
        assert!(search_matches(
            &tokens(query),
            language.text("Everywhere"),
            "Cmd+Z",
            language.text("Undo")
        ));
    }
    assert!(search_matches(
        &tokens("cmd z"),
        language.text("Everywhere"),
        "Cmd+Z",
        language.text("Undo")
    ));
    assert!(!search_matches(
        &tokens("曝光"),
        language.text("Everywhere"),
        "Cmd+Z",
        language.text("Undo")
    ));
}

#[test]
fn shots_language_preferences_and_empty_workspace() {
    use crate::app::preferences::Tab;
    for (name, tab) in [
        ("language-preferences-general", Tab::General),
        ("language-preferences-catalog", Tab::Catalog),
        ("language-preferences-profiles", Tab::Profiles),
        (
            "language-preferences-external-editing",
            Tab::ExternalEditing,
        ),
        ("language-preferences-performance", Tab::Performance),
        ("language-preferences-display", Tab::Display),
        ("language-preferences-shortcuts", Tab::Shortcuts),
        ("language-preferences-extensions", Tab::Extensions),
    ] {
        crate::app::ui::shots::shot(
            name,
            egui::vec2(1100., 900.),
            move |editor, _| {
                editor.onboarding.visible = false;
                editor.open_preferences(tab);
            },
            |editor, ctx| editor.preferences_window(ctx),
        );
    }
    crate::app::ui::shots::shot(
        "language-empty-workspace",
        egui::vec2(1200., 850.),
        |_, _| {},
        |editor, ctx| {
            crate::app::ui::shots::panel(ctx, 1200., |ui| editor.draw(ui));
        },
    );
}

#[test]
fn language_toolbar_accessibility_matches_its_translated_label() {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    set_language(&ctx, Language::SimplifiedChinese);
    let mut tree = None;
    for _ in 0..3 {
        let mut output = ctx.run_ui(Default::default(), |ui| {
            crate::app::ui::widgets::toolbar_action_sized(
                ui,
                "Reference",
                egui::vec2(160., 32.),
                true,
                true,
                0,
            );
        });
        output.textures_delta.clear();
        tree = output.platform_output.accesskit_update;
    }
    assert!(
        tree.unwrap()
            .nodes
            .iter()
            .any(|(_, node)| node.label() == Some("参考"))
    );
}
