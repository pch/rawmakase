use super::{Action, KeyEquivalent};
use objc2::runtime::Sel;
use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, rc::Retained, sel,
};
use objc2_app_kit::{
    NSApplication, NSEventModifierFlags, NSMenu, NSMenuItem, NSMenuItemValidation,
};
use objc2_foundation::{NSObject, NSObjectProtocol, NSString};
use std::borrow::Cow;
use std::sync::mpsc::{self, Receiver, Sender};

struct TargetState {
    send: Sender<Action>,
    wake: Box<dyn Fn()>,
    actions: Vec<Action>,
}

define_class!(
    // SAFETY: NSObject has no subclass requirements; all access is on the main thread.
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    #[ivars = TargetState]
    struct MenuTarget;

    unsafe impl NSObjectProtocol for MenuTarget {}
    // SAFETY: validation only reports the state last supplied by the editor.
    unsafe impl NSMenuItemValidation for MenuTarget {
        #[unsafe(method(validateMenuItem:))]
        fn validate(&self, item: &NSMenuItem) -> bool { item.isEnabled() }
    }

    impl MenuTarget {
        #[unsafe(method(choose:))]
        fn choose(&self, item: &NSMenuItem) {
            if let Ok(index) = usize::try_from(item.tag())
                && let Some(action) = self.ivars().actions.get(index)
                && self.ivars().send.send(*action).is_ok()
            {
                (self.ivars().wake)();
            }
        }
    }
);

/// Kept on the UI thread for as long as native menu items can send actions.
/// No worker or shutdown wait: callbacks queue a choice on the main thread.
struct Menu {
    target: Retained<MenuTarget>,
    items: Vec<(Action, Retained<NSMenuItem>)>,
    receive: Receiver<Action>,
    /// The key equivalents last set on the items that follow the key map.
    keys: Vec<(Action, Option<KeyEquivalent>)>,
    titles: Vec<(Title, Retained<NSMenuItem>)>,
}

enum Title {
    Message(&'static str),
    Application { verb: &'static str, name: String },
}
impl Title {
    fn translated(&self, translate: &impl Fn(&'static str) -> &'static str) -> Cow<'static, str> {
        match self {
            Self::Message(message) => Cow::Borrowed(translate(message)),
            Self::Application { verb, name } => Cow::Owned(format!("{} {name}", translate(verb))),
        }
    }
}

impl Menu {
    fn install(wake: impl Fn() + 'static) -> Option<Self> {
        let mtm = MainThreadMarker::new()?;
        let app = NSApplication::sharedApplication(mtm);
        let bar = app.mainMenu()?;
        let application = bar.itemAtIndex(0)?.submenu()?;
        let (send, receive) = mpsc::channel();
        // Each item's fixed key is `Action::fixed_key_equivalent`'s; the key
        // map's items get theirs from `set_key_equivalents`.
        type Entry = (Action, &'static str);
        // A menu's entries, or a submenu's when it has a title, as Photo's
        // Stacking; a menu named again is the one made before.
        let definitions: &[(&'static str, Option<&'static str>, &[Entry])] = &[
            (
                "File",
                None,
                &[
                    (Action::NewCatalog, "New Catalog…"),
                    (Action::OpenCatalog, "Open Catalog…"),
                    (Action::AddFolder, "Add Folder…"),
                    (Action::ImportPhotos, "Import Photos…"),
                    (Action::Export, "Export…"),
                    (Action::Close, "Close Window"),
                ],
            ),
            (
                "Edit",
                None,
                &[
                    (Action::Undo, "Undo"),
                    (Action::Redo, "Redo"),
                    (Action::Cut, "Cut"),
                    (Action::Copy, "Copy"),
                    (Action::Paste, "Paste"),
                    (Action::SelectAll, "Select All"),
                ],
            ),
            (
                "Photo",
                None,
                &[(Action::EditIn, "Edit in External Editor")],
            ),
            ("Photo", Some("Photo Merge"), &[(Action::MergeHdr, "HDR…")]),
            (
                "Photo",
                Some("Stacking"),
                &[(Action::AutoStack, "Auto-Stack by Capture Time…")],
            ),
            (
                "View",
                None,
                &[
                    (Action::Library, "Library"),
                    (Action::Develop, "Develop"),
                    (Action::Sidebar, "Show Sidebar"),
                    (Action::Inspector, "Show Inspector"),
                    (Action::Filmstrip, "Show Filmstrip"),
                    (Action::LightsOut, "Lights Out"),
                    (Action::Fullscreen, "Enter Full Screen"),
                ],
            ),
            (
                "Help",
                None,
                &[
                    (Action::Shortcuts, "Keyboard Shortcuts"),
                    (Action::ReportIssue, "Report an Issue…"),
                ],
            ),
        ];
        let actions = std::iter::once(Action::Preferences)
            .chain(
                definitions
                    .iter()
                    .flat_map(|(_, _, entries)| entries.iter().map(|e| e.0)),
            )
            .collect();
        let allocated = MenuTarget::alloc(mtm).set_ivars(TargetState {
            send,
            wake: Box::new(wake),
            actions,
        });
        // SAFETY: initialize NSObject once, with the ivars already set.
        let target: Retained<MenuTarget> = unsafe { msg_send![super(allocated), init] };
        let mut menu = Self {
            target,
            items: Vec::new(),
            receive,
            keys: Vec::new(),
            titles: Vec::new(),
        };
        let preferences = menu.item(Action::Preferences, "Preferences…");
        application.insertItem_atIndex(&preferences, 2);
        application.insertItem_atIndex(&NSMenuItem::separatorItem(mtm), 3);
        // The winit application menu and its guarded Quit action stay in place.
        for (title, nested, entries) in definitions {
            if *title == "Help" {
                let window = submenu(&bar, "Window", mtm);
                for (label, action, key) in [
                    ("Minimize", sel!(performMiniaturize:), "m"),
                    ("Zoom", sel!(performZoom:), ""),
                    ("Bring All to Front", sel!(arrangeInFront:), ""),
                ] {
                    // SAFETY: standard AppKit responder-chain selectors, all taking a sender.
                    let item = unsafe {
                        NSMenuItem::initWithTitle_action_keyEquivalent(
                            mtm.alloc(),
                            &NSString::from_str(label),
                            Some(action),
                            &NSString::from_str(key),
                        )
                    };
                    window.addItem(&item);
                }
                app.setWindowsMenu(Some(&window));
            }
            let top = bar
                .itemWithTitle(&NSString::from_str(title))
                .and_then(|item| item.submenu())
                .unwrap_or_else(|| submenu(&bar, title, mtm));
            top.setAutoenablesItems(false);
            let sub = match nested {
                Some(nested) => {
                    let sub = submenu(&top, nested, mtm);
                    sub.setAutoenablesItems(false);
                    sub
                }
                None => top.clone(),
            };
            for (action, label) in *entries {
                if matches!(
                    action,
                    Action::Cut
                        | Action::Sidebar
                        | Action::Fullscreen
                        | Action::Export
                        | Action::Close
                ) {
                    sub.addItem(&NSMenuItem::separatorItem(mtm));
                }
                sub.addItem(&menu.item(*action, label));
            }
            if *title == "Help" {
                app.setHelpMenu(Some(&top));
            }
        }
        let mut names = vec![
            "Preferences…",
            "Window",
            "Minimize",
            "Zoom",
            "Bring All to Front",
            "About RAWmakase",
            "Hide RAWmakase",
            "Hide Others",
            "Show All",
            "Quit RAWmakase",
            "Services",
        ];
        for (title, nested, entries) in definitions {
            names.push(title);
            if let Some(nested) = nested {
                names.push(nested);
            }
            names.extend(entries.iter().map(|(_, label)| *label));
        }
        collect_titles(&bar, &names, &mut menu.titles);
        Some(menu)
    }

    fn item(&mut self, action: Action, label: &str) -> Retained<NSMenuItem> {
        let mtm = self.target.mtm();
        let key = action.fixed_key_equivalent().unwrap_or_default();
        // SAFETY: target implements choose: with NSMenuItem as sender and is retained by Menu.
        let item = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                mtm.alloc(),
                &NSString::from_str(label),
                Some(sel!(choose:)),
                &NSString::from_str(&key.key),
            )
        };
        item.setTag(self.items.len() as isize);
        item.setKeyEquivalentModifierMask(modifier_mask(&key));
        // SAFETY: the target lives until Drop clears every item's target and action.
        unsafe {
            item.setTarget(Some(&self.target));
        }
        item.setEnabled(false);
        self.items.push((action, item.clone()));
        item
    }

    /// Sets the key equivalents of the items that follow the key map, where
    /// they changed. None leaves an item with no key.
    fn set_keys(&mut self, keys: &[(Action, Option<KeyEquivalent>)]) {
        if self.keys == keys {
            return;
        }
        for (action, key) in keys {
            if action.fixed_key() {
                continue;
            }
            for (_, item) in self.items.iter().filter(|(a, _)| a == action) {
                let key = key.clone().unwrap_or_default();
                item.setKeyEquivalent(&NSString::from_str(&key.key));
                item.setKeyEquivalentModifierMask(modifier_mask(&key));
            }
        }
        self.keys = keys.to_vec();
    }

    fn take_actions(&self) -> Vec<Action> {
        self.receive.try_iter().collect()
    }

    fn update(
        &self,
        state: impl Fn(Action) -> (bool, bool),
        translate: impl Fn(&'static str) -> &'static str,
    ) {
        for (source, item) in &self.titles {
            let title = source.translated(&translate);
            if item.title().to_string() != title.as_ref() {
                item.setTitle(&NSString::from_str(&title));
            }
            if let Some(submenu) = item.submenu()
                && submenu.title().to_string() != title.as_ref()
            {
                submenu.setTitle(&NSString::from_str(&title));
            }
        }
        for (action, item) in &self.items {
            let (enabled, checked) = state(*action);
            item.setEnabled(enabled);
            item.setState(if checked { 1 } else { 0 });
            if *action == Action::Fullscreen {
                item.setTitle(&NSString::from_str(translate(if checked {
                    "Exit Full Screen"
                } else {
                    "Enter Full Screen"
                })));
            }
        }
    }
}

fn application_title(action: Option<Sel>, title: &str) -> Option<Title> {
    let (_, verb, prefix) = [
        (sel!(orderFrontStandardAboutPanel:), "About", "About "),
        (sel!(hide:), "Hide", "Hide "),
        (sel!(terminate:), "Quit", "Quit "),
        (sel!(performClose:), "Quit", "Quit "),
    ]
    .into_iter()
    .find(|(selector, _, prefix)| action == Some(*selector) && title.starts_with(prefix))?;
    Some(Title::Application {
        verb,
        name: title.strip_prefix(prefix)?.into(),
    })
}

fn collect_titles(
    menu: &NSMenu,
    names: &[&'static str],
    titles: &mut Vec<(Title, Retained<NSMenuItem>)>,
) {
    for index in 0..menu.numberOfItems() {
        let Some(item) = menu.itemAtIndex(index) else {
            continue;
        };
        let title = item.title().to_string();
        if let Some(title) = application_title(item.action(), &title) {
            titles.push((title, item.clone()));
        } else if let Some(english) = names.iter().find(|name| **name == title) {
            titles.push((Title::Message(english), item.clone()));
        }
        if let Some(submenu) = item.submenu() {
            collect_titles(&submenu, names, titles);
        }
    }
}

impl Drop for Menu {
    fn drop(&mut self) {
        for (_, item) in &self.items {
            // SAFETY: disconnect the weak targets before releasing their owner.
            unsafe {
                item.setTarget(None);
                item.setAction(None);
            }
            item.setEnabled(false);
        }
    }
}

fn submenu(bar: &NSMenu, title: &str, mtm: MainThreadMarker) -> Retained<NSMenu> {
    let sub = NSMenu::initWithTitle(mtm.alloc(), &NSString::from_str(title));
    let top = NSMenuItem::new(mtm);
    top.setTitle(&NSString::from_str(title));
    top.setSubmenu(Some(&sub));
    bar.addItem(&top);
    sub
}

// AppKit objects stay on the UI thread; Editor remains usable in headless workers.
thread_local! { static MENU: std::cell::RefCell<Option<Menu>> = const { std::cell::RefCell::new(None) }; }

pub(crate) fn install(wake: impl Fn() + 'static) -> bool {
    MENU.with_borrow_mut(|menu| {
        if menu.is_none() {
            *menu = Menu::install(wake);
        }
        menu.is_some()
    })
}
/// `key`'s modifiers as AppKit's mask.
fn modifier_mask(key: &KeyEquivalent) -> NSEventModifierFlags {
    let mut mask = NSEventModifierFlags::empty();
    for (on, flag) in [
        (key.command, NSEventModifierFlags::Command),
        (key.shift, NSEventModifierFlags::Shift),
        (key.option, NSEventModifierFlags::Option),
        (key.control, NSEventModifierFlags::Control),
    ] {
        if on {
            mask |= flag;
        }
    }
    mask
}

pub(crate) fn take_actions() -> Vec<Action> {
    MENU.with_borrow(|menu| menu.as_ref().map(Menu::take_actions).unwrap_or_default())
}
pub(crate) fn set_key_equivalents(keys: &[(Action, Option<KeyEquivalent>)]) {
    MENU.with_borrow_mut(|menu| {
        if let Some(menu) = menu {
            menu.set_keys(keys);
        }
    });
}
pub(crate) fn update(
    state: impl Fn(Action) -> (bool, bool),
    translate: impl Fn(&'static str) -> &'static str,
) {
    MENU.with_borrow(|menu| {
        if let Some(menu) = menu {
            menu.update(state, translate);
        }
    });
}
pub(crate) fn clear() {
    MENU.with_borrow_mut(|menu| {
        menu.take();
    });
}

#[cfg(test)]
mod language_tests {
    use super::*;
    #[test]
    fn language_menu_actions_keep_the_actual_process_display_name() {
        assert!(application_title(Some(sel!(performClose:)), "Close Window").is_none());
        for name in ["rawmakase", "RAWmakase", "Photo Editor"] {
            for (selector, prefix, translated) in [
                (sel!(orderFrontStandardAboutPanel:), "About", "关于"),
                (sel!(hide:), "Hide", "隐藏"),
                (sel!(terminate:), "Quit", "退出"),
                (sel!(performClose:), "Quit", "退出"),
            ] {
                let original = format!("{prefix} {name}");
                let title = application_title(Some(selector), &original).unwrap();
                assert_eq!(title.translated(&|key| key), original);
                assert_eq!(
                    title.translated(&|key| match key {
                        "About" => "关于",
                        "Hide" => "隐藏",
                        "Quit" => "退出",
                        _ => key,
                    }),
                    format!("{translated} {name}")
                );
            }
        }
    }
}
