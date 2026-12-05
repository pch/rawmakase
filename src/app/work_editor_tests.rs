//! Editor tests of `work`: the whole editor driven through its frames.
use crate::app::testing::*;
use crate::app::*;

#[test]
fn edited_previews_take_the_computer_only_with_the_library_in_front_and_nothing_else_rendering()
-> anyhow::Result<()> {
    use crate::app::library::Pace;
    let (_directory, mut editor, _) = editor_with_catalog(&["a.RAF"])?;
    editor.core.module = Module::Library;
    assert_eq!(editor.preview_pace(), Pace::Full);
    editor.core.module = Module::Develop;
    assert_eq!(editor.preview_pace(), Pace::Background);
    // An output a command started, still running in the Library.
    editor.core.module = Module::Library;
    editor.core.automation.hold_running_output();
    assert_eq!(editor.preview_pace(), Pace::Background);
    editor.core.automation.cancel_outputs();
    assert_eq!(editor.preview_pace(), Pace::Full);
    Ok(())
}

#[test]
fn work_table_core_rows_match_core_kinds_in_order() {
    let table_core: Vec<super::Kind> = super::WORK
        .iter()
        .filter(|row| row.core)
        .map(|row| row.kind)
        .collect();
    assert_eq!(table_core, crate::app::work_core::CORE_KINDS);
}
