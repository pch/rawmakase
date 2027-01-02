use crate::platform::menu::{Action, KeyEquivalent};
use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, rc::Retained, sel,
};
use objc2_app_kit::{
    NSApplication, NSEventModifierFlags, NSMenu, NSMenuItem, NSMenuItemValidation,
};
use objc2_foundation::{NSObject, NSObjectProtocol, NSString, ns_string};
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
    /// The names and hover tips Open Recent last showed; none until it has
    /// been set.
    recent: Option<Vec<(String, String)>>,
    /// Choices taken from `receive` while the list changed, still to hand over.
    waiting: Vec<Action>,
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
        let definitions = super::MENUS;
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
            recent: None,
            waiting: Vec::new(),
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
                    let sub = top
                        .itemWithTitle(&NSString::from_str(nested))
                        .and_then(|item| item.submenu())
                        .unwrap_or_else(|| submenu(&top, nested, mtm));
                    sub.setAutoenablesItems(false);
                    sub
                }
                None => top.clone(),
            };
            for (action, label) in *entries {
                if super::separated(*action) {
                    sub.addItem(&NSMenuItem::separatorItem(mtm));
                }
                sub.addItem(&menu.item(*action, label));
            }
            if *title == "Help" {
                app.setHelpMenu(Some(&top));
            }
        }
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

    /// Gives Open Recent's items the names and hover tips of `recent` where it changed, hides the
    /// rest, and turns the submenu off while there are none.
    fn set_recent(&mut self, recent: Vec<(String, String)>) {
        if self.recent.as_ref() == Some(&recent) {
            return;
        }
        // A catalog chosen from the list as it was may have another's place now.
        let chosen = self.receive.try_iter();
        self.waiting
            .extend(chosen.filter(|a| !matches!(a, Action::OpenRecent(_))));
        for (action, item) in &self.items {
            match action {
                Action::OpenRecent(index) => {
                    let catalog = recent.get(*index);
                    item.setHidden(catalog.is_none());
                    if let Some((name, tip)) = catalog {
                        item.setTitle(&NSString::from_str(name));
                        item.setToolTip(Some(&NSString::from_str(tip)));
                    }
                }
                Action::ClearRecent => {
                    // SAFETY: a plain getter; the item is alive and on the main thread.
                    if let Some(submenu) = unsafe { item.parentItem() } {
                        submenu.setEnabled(!recent.is_empty());
                    }
                }
                _ => {}
            }
        }
        self.recent = Some(recent);
    }

    fn take_actions(&mut self) -> Vec<Action> {
        let mut chosen = std::mem::take(&mut self.waiting);
        chosen.extend(self.receive.try_iter());
        chosen
    }

    fn update(&self, state: impl Fn(Action) -> (bool, bool)) {
        for (action, item) in &self.items {
            let (enabled, checked) = state(*action);
            item.setEnabled(enabled);
            item.setState(if checked { 1 } else { 0 });
            if *action == Action::Fullscreen {
                item.setTitle(if checked {
                    ns_string!("Exit Full Screen")
                } else {
                    ns_string!("Enter Full Screen")
                });
            }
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
    MENU.with_borrow_mut(|menu| menu.as_mut().map(Menu::take_actions).unwrap_or_default())
}
pub(crate) fn set_key_equivalents(keys: &[(Action, Option<KeyEquivalent>)]) {
    MENU.with_borrow_mut(|menu| {
        if let Some(menu) = menu {
            menu.set_keys(keys);
        }
    });
}
pub(crate) fn set_recent(recent: Vec<(String, String)>) {
    MENU.with_borrow_mut(|menu| {
        if let Some(menu) = menu {
            menu.set_recent(recent);
        }
    });
}
pub(crate) fn update(state: impl Fn(Action) -> (bool, bool)) {
    MENU.with_borrow(|menu| {
        if let Some(menu) = menu {
            menu.update(state);
        }
    });
}
pub(crate) fn clear() {
    MENU.with_borrow_mut(|menu| {
        menu.take();
    });
}
