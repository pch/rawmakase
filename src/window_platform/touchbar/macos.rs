use super::{Action, ColorLabel, Flag, MetadataState, Mode, State, Toggle};
use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, rc::Retained, sel,
};
use objc2_app_kit::{
    NSButton, NSColor, NSCustomTouchBarItem, NSLayoutConstraintOrientation, NSPopoverTouchBarItem,
    NSScrollElasticity, NSScrollView, NSStackView, NSTouchBar, NSTouchBarItem,
    NSTouchBarItemIdentifier, NSTouchBarItemIdentifierFixedSpaceSmall,
    NSTouchBarItemIdentifierFlexibleSpace, NSTouchBarItemPriorityHigh,
    NSUserInterfaceLayoutOrientation, NSView, NSWindow,
};
use objc2_foundation::{
    NSArray, NSEdgeInsets, NSObject, NSObjectProtocol, NSPoint, NSRect, NSSet, NSSize, NSString,
    ns_string,
};
use std::sync::mpsc::{self, Receiver, Sender};
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};

/// Standard Touch Bar item height in points.
const TOUCH_BAR_HEIGHT: f64 = 30.0;
/// Extra horizontal space added to each button's intrinsic fitting width so
/// labels keep symmetric left and right padding.
const BUTTON_HORIZONTAL_PADDING: f64 = 20.0;
/// Minimum width for collapsed metadata popover triggers (`Flag`, `Rate`,
/// `Color`) so dynamic labels do not jump or clip.
const METADATA_TRIGGER_MIN_WIDTH: f64 = 72.0;

fn id_lib_flags() -> &'static NSString {
    ns_string!("com.rawmakase.touchbar.library.flags")
}
fn id_lib_rating() -> &'static NSString {
    ns_string!("com.rawmakase.touchbar.library.rating")
}
fn id_lib_color() -> &'static NSString {
    ns_string!("com.rawmakase.touchbar.library.color")
}
fn id_lib_export() -> &'static NSString {
    ns_string!("com.rawmakase.touchbar.library.export")
}

fn id_dev_flag() -> &'static NSString {
    ns_string!("com.rawmakase.touchbar.develop.flag")
}
fn id_dev_rating() -> &'static NSString {
    ns_string!("com.rawmakase.touchbar.develop.rating")
}
fn id_dev_color() -> &'static NSString {
    ns_string!("com.rawmakase.touchbar.develop.color")
}
fn id_dev_actions() -> &'static NSString {
    ns_string!("com.rawmakase.touchbar.develop.actions")
}

fn id_popover_content() -> &'static NSString {
    ns_string!("com.rawmakase.touchbar.popover.content")
}

const FLAG_OPTIONS: [(Flag, &str); 2] = [(Flag::Pick, "Pick"), (Flag::Reject, "Reject")];

const RATING_OPTIONS: [(u8, &str); 6] = [
    (0, "None"),
    (1, "★"),
    (2, "★★"),
    (3, "★★★"),
    (4, "★★★★"),
    (5, "★★★★★"),
];

const COLOR_OPTIONS: [(ColorLabel, &str); 6] = [
    (ColorLabel::None, "None"),
    (ColorLabel::Red, "🔴 Red"),
    (ColorLabel::Yellow, "🟡 Yellow"),
    (ColorLabel::Green, "🟢 Green"),
    (ColorLabel::Blue, "🔵 Blue"),
    (ColorLabel::Purple, "🟣 Purple"),
];

fn tag_of(action: Action) -> isize {
    match action {
        Action::Flag(Flag::Pick) => 1,
        Action::Flag(Flag::Reject) => 2,
        Action::Rating(r) => 10 + isize::from(r),
        Action::ColorLabel(ColorLabel::None) => 20,
        Action::ColorLabel(ColorLabel::Red) => 21,
        Action::ColorLabel(ColorLabel::Yellow) => 22,
        Action::ColorLabel(ColorLabel::Green) => 23,
        Action::ColorLabel(ColorLabel::Blue) => 24,
        Action::ColorLabel(ColorLabel::Purple) => 25,
        Action::Undo => 30,
        Action::Redo => 31,
        Action::BeforeAfter => 32,
        Action::Clipping => 33,
        Action::AutoTone => 34,
        Action::Crop => 35,
        Action::Export => 36,
    }
}

fn action_of(tag: isize) -> Option<Action> {
    match tag {
        1 => Some(Action::Flag(Flag::Pick)),
        2 => Some(Action::Flag(Flag::Reject)),
        10..=15 => Some(Action::Rating((tag - 10) as u8)),
        20 => Some(Action::ColorLabel(ColorLabel::None)),
        21 => Some(Action::ColorLabel(ColorLabel::Red)),
        22 => Some(Action::ColorLabel(ColorLabel::Yellow)),
        23 => Some(Action::ColorLabel(ColorLabel::Green)),
        24 => Some(Action::ColorLabel(ColorLabel::Blue)),
        25 => Some(Action::ColorLabel(ColorLabel::Purple)),
        30 => Some(Action::Undo),
        31 => Some(Action::Redo),
        32 => Some(Action::BeforeAfter),
        33 => Some(Action::Clipping),
        34 => Some(Action::AutoTone),
        35 => Some(Action::Crop),
        36 => Some(Action::Export),
        _ => None,
    }
}

struct TargetState {
    send: Sender<Action>,
    wake: Box<dyn Fn()>,
}

define_class!(
    // SAFETY: NSObject has no subclass requirements; all access stays on the main thread.
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    #[ivars = TargetState]
    struct TouchBarTarget;

    unsafe impl NSObjectProtocol for TouchBarTarget {}

    impl TouchBarTarget {
        #[unsafe(method(pressButton:))]
        fn press_button(&self, button: &NSButton) {
            if let Some(action) = action_of(button.tag())
                && self.ivars().send.send(action).is_ok()
            {
                (self.ivars().wake)();
            }
        }
    }
);

struct PopoverControl<T: Copy> {
    popover: Retained<NSPopoverTouchBarItem>,
    trigger: Retained<NSButton>,
    options: Vec<(T, Retained<NSButton>)>,
}

impl<T: Copy + PartialEq> PopoverControl<T> {
    fn update(&self, enabled: bool, selected: Option<T>, label: &NSString, highlight: bool) {
        self.trigger.setEnabled(enabled);
        self.trigger.setTitle(label);
        set_button_accent(&self.trigger, highlight);
        if !enabled {
            self.dismiss();
        }
        for (value, button) in &self.options {
            button.setEnabled(enabled);
            set_button_accent(button, selected == Some(*value));
        }
    }

    fn dismiss(&self) {
        // SAFETY: `dismissPopover:` takes an optional sender on the main thread.
        unsafe {
            self.popover.dismissPopover(None);
        }
    }

    fn disconnect(&self) {
        self.dismiss();
        disconnect_button(&self.trigger);
        for (_, button) in &self.options {
            disconnect_button(button);
        }
    }
}

struct LibraryBar {
    bar: Retained<NSTouchBar>,
    flags: Vec<(Flag, Retained<NSButton>)>,
    rating: PopoverControl<u8>,
    color: PopoverControl<ColorLabel>,
    export: Retained<NSButton>,
}

struct DevelopBar {
    bar: Retained<NSTouchBar>,
    flag: PopoverControl<Flag>,
    rating: PopoverControl<u8>,
    color: PopoverControl<ColorLabel>,
    undo: Retained<NSButton>,
    redo: Retained<NSButton>,
    before: Retained<NSButton>,
    clipping: Retained<NSButton>,
    auto_tone: Retained<NSButton>,
    crop: Retained<NSButton>,
    export: Retained<NSButton>,
}

/// Kept on the UI thread for as long as the window's Touch Bar can send actions.
/// No worker or shutdown wait: callbacks queue an action on the main thread.
struct TouchBar {
    window: Retained<NSWindow>,
    target: Retained<TouchBarTarget>,
    library: LibraryBar,
    develop: DevelopBar,
    receive: Receiver<Action>,
    shown_mode: Mode,
    last_state: Option<State>,
}

impl TouchBar {
    fn install(window: &impl HasWindowHandle, wake: impl Fn() + 'static) -> Option<Self> {
        let mtm = MainThreadMarker::new()?;
        let handle = window.window_handle().ok()?;
        let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
            return None;
        };
        // SAFETY: eframe supplies a live NSView, and this runs on the main thread.
        let view = unsafe { &*handle.ns_view.as_ptr().cast::<NSView>() };
        let window = view.window()?;
        let (send, receive) = mpsc::channel();
        let allocated = TouchBarTarget::alloc(mtm).set_ivars(TargetState {
            send,
            wake: Box::new(wake),
        });
        // SAFETY: initialize NSObject once, with the ivars already set.
        let target: Retained<TouchBarTarget> = unsafe { msg_send![super(allocated), init] };

        let library = build_library_bar(mtm, &target);
        let develop = build_develop_bar(mtm, &target);

        Some(Self {
            window,
            target,
            library,
            develop,
            receive,
            shown_mode: Mode::Hidden,
            last_state: None,
        })
    }

    fn take_actions(&mut self) -> Vec<Action> {
        let actions: Vec<Action> = self.receive.try_iter().collect();
        if !actions.is_empty() {
            for action in &actions {
                match action {
                    Action::Flag(_) => self.develop.flag.dismiss(),
                    Action::Rating(_) => {
                        self.library.rating.dismiss();
                        self.develop.rating.dismiss();
                    }
                    Action::ColorLabel(_) => {
                        self.library.color.dismiss();
                        self.develop.color.dismiss();
                    }
                    _ => {}
                }
            }
            // Re-apply item states on the next update so highlights snap back if
            // the editor rejected or failed to save an action.
            self.last_state = None;
        }
        actions
    }

    fn update(&mut self, state: State) {
        if self.last_state == Some(state) {
            return;
        }
        let mode_changed = self.shown_mode != state.mode;
        match state.mode {
            Mode::Hidden => {
                if mode_changed {
                    self.library.rating.dismiss();
                    self.library.color.dismiss();
                    self.develop.flag.dismiss();
                    self.develop.rating.dismiss();
                    self.develop.color.dismiss();
                    self.window.setTouchBar(None);
                }
            }
            Mode::Library => {
                update_library_flags(&self.library.flags, state.metadata);
                update_rating_popover(&self.library.rating, state.metadata);
                update_color_popover(&self.library.color, state.metadata);
                self.library.export.setEnabled(state.can_export);
                if mode_changed {
                    self.develop.flag.dismiss();
                    self.develop.rating.dismiss();
                    self.develop.color.dismiss();
                    self.window.setTouchBar(Some(&self.library.bar));
                }
            }
            Mode::Develop => {
                update_flag_popover(&self.develop.flag, state.metadata);
                update_rating_popover(&self.develop.rating, state.metadata);
                update_color_popover(&self.develop.color, state.metadata);
                self.develop.undo.setEnabled(state.develop.can_undo);
                self.develop.redo.setEnabled(state.develop.can_redo);
                update_toggle(&self.develop.before, state.develop.before_after);
                update_toggle(&self.develop.clipping, state.develop.clipping);
                self.develop
                    .auto_tone
                    .setEnabled(state.develop.can_auto_tone);
                update_toggle(&self.develop.crop, state.develop.crop);
                self.develop.export.setEnabled(state.can_export);
                if mode_changed {
                    self.library.rating.dismiss();
                    self.library.color.dismiss();
                    self.window.setTouchBar(Some(&self.develop.bar));
                }
            }
        }
        self.shown_mode = state.mode;
        self.last_state = Some(state);
    }
}

impl Drop for TouchBar {
    fn drop(&mut self) {
        self.window.setTouchBar(None);
        for (_, button) in &self.library.flags {
            disconnect_button(button);
        }
        self.library.rating.disconnect();
        self.library.color.disconnect();
        disconnect_button(&self.library.export);

        self.develop.flag.disconnect();
        self.develop.rating.disconnect();
        self.develop.color.disconnect();
        for button in [
            &self.develop.undo,
            &self.develop.redo,
            &self.develop.before,
            &self.develop.clipping,
            &self.develop.auto_tone,
            &self.develop.crop,
            &self.develop.export,
        ] {
            disconnect_button(button);
        }
        let _ = &self.target;
    }
}

fn build_library_bar(mtm: MainThreadMarker, target: &TouchBarTarget) -> LibraryBar {
    let flags: Vec<(Flag, Retained<NSButton>)> = FLAG_OPTIONS
        .iter()
        .map(|&(flag, title)| {
            (
                flag,
                make_action_button(mtm, target, &NSString::from_str(title), Action::Flag(flag)),
            )
        })
        .collect();
    let flag_views: Vec<&NSView> = flags.iter().map(|(_, b)| -> &NSView { b }).collect();
    let flags_item = make_stack_item(mtm, id_lib_flags(), &flag_views, 6.0);
    flags_item.setVisibilityPriority(NSTouchBarItemPriorityHigh);

    let rating = build_rating_popover(mtm, target, id_lib_rating());
    let color = build_color_popover(mtm, target, id_lib_color());

    let export = make_action_button(mtm, target, ns_string!("Export…"), Action::Export);
    let export_item = make_button_item(mtm, id_lib_export(), &export);

    let bar = NSTouchBar::new(mtm);
    let templates: [&NSTouchBarItem; 4] =
        [&flags_item, &rating.popover, &color.popover, &export_item];
    bar.setTemplateItems(&NSSet::from_slice(&templates));
    // SAFETY: Apple's standard Touch Bar spacer constants are static NSString references.
    let (small_space, flex_space) = unsafe {
        (
            NSTouchBarItemIdentifierFixedSpaceSmall,
            NSTouchBarItemIdentifierFlexibleSpace,
        )
    };
    let ids: [&NSTouchBarItemIdentifier; 6] = [
        id_lib_flags(),
        small_space,
        id_lib_rating(),
        id_lib_color(),
        flex_space,
        id_lib_export(),
    ];
    bar.setDefaultItemIdentifiers(&NSArray::from_slice(&ids));

    LibraryBar {
        bar,
        flags,
        rating,
        color,
        export,
    }
}

fn build_develop_bar(mtm: MainThreadMarker, target: &TouchBarTarget) -> DevelopBar {
    let flag = build_flag_popover(mtm, target, id_dev_flag());
    let rating = build_rating_popover(mtm, target, id_dev_rating());
    let color = build_color_popover(mtm, target, id_dev_color());

    let undo = make_action_button(mtm, target, ns_string!("Undo"), Action::Undo);
    let redo = make_action_button(mtm, target, ns_string!("Redo"), Action::Redo);
    let before = make_action_button(mtm, target, ns_string!("Before"), Action::BeforeAfter);
    let clipping = make_action_button(mtm, target, ns_string!("Clip"), Action::Clipping);
    let auto_tone = make_action_button(mtm, target, ns_string!("Auto"), Action::AutoTone);
    let crop = make_action_button(mtm, target, ns_string!("Crop"), Action::Crop);
    let export = make_action_button(mtm, target, ns_string!("Export…"), Action::Export);

    let action_views: [&NSView; 7] = [&undo, &redo, &before, &clipping, &auto_tone, &crop, &export];
    let actions_item = make_scrollable_strip_item(mtm, id_dev_actions(), &action_views);

    let bar = NSTouchBar::new(mtm);
    let templates: [&NSTouchBarItem; 4] = [
        &flag.popover,
        &rating.popover,
        &color.popover,
        &actions_item,
    ];
    bar.setTemplateItems(&NSSet::from_slice(&templates));
    // SAFETY: Apple's standard Touch Bar spacer constant is a static NSString reference.
    let small_space = unsafe { NSTouchBarItemIdentifierFixedSpaceSmall };
    let ids: [&NSTouchBarItemIdentifier; 5] = [
        id_dev_flag(),
        id_dev_rating(),
        id_dev_color(),
        small_space,
        id_dev_actions(),
    ];
    bar.setDefaultItemIdentifiers(&NSArray::from_slice(&ids));

    DevelopBar {
        bar,
        flag,
        rating,
        color,
        undo,
        redo,
        before,
        clipping,
        auto_tone,
        crop,
        export,
    }
}

fn build_flag_popover(
    mtm: MainThreadMarker,
    target: &TouchBarTarget,
    id: &NSTouchBarItemIdentifier,
) -> PopoverControl<Flag> {
    let options: Vec<(Flag, Retained<NSButton>)> = FLAG_OPTIONS
        .iter()
        .map(|&(flag, title)| {
            (
                flag,
                make_action_button(mtm, target, &NSString::from_str(title), Action::Flag(flag)),
            )
        })
        .collect();
    build_popover(mtm, id, ns_string!("Flag"), options)
}

fn build_rating_popover(
    mtm: MainThreadMarker,
    target: &TouchBarTarget,
    id: &NSTouchBarItemIdentifier,
) -> PopoverControl<u8> {
    let options: Vec<(u8, Retained<NSButton>)> = RATING_OPTIONS
        .iter()
        .map(|&(rating, title)| {
            (
                rating,
                make_action_button(
                    mtm,
                    target,
                    &NSString::from_str(title),
                    Action::Rating(rating),
                ),
            )
        })
        .collect();
    build_popover(mtm, id, ns_string!("Rate"), options)
}

fn build_color_popover(
    mtm: MainThreadMarker,
    target: &TouchBarTarget,
    id: &NSTouchBarItemIdentifier,
) -> PopoverControl<ColorLabel> {
    let options: Vec<(ColorLabel, Retained<NSButton>)> = COLOR_OPTIONS
        .iter()
        .map(|&(label, title)| {
            (
                label,
                make_action_button(
                    mtm,
                    target,
                    &NSString::from_str(title),
                    Action::ColorLabel(label),
                ),
            )
        })
        .collect();
    build_popover(mtm, id, ns_string!("Color"), options)
}

fn build_popover<T: Copy>(
    mtm: MainThreadMarker,
    id: &NSTouchBarItemIdentifier,
    title: &NSString,
    options: Vec<(T, Retained<NSButton>)>,
) -> PopoverControl<T> {
    let popover = NSPopoverTouchBarItem::initWithIdentifier(mtm.alloc(), id);
    popover.setVisibilityPriority(NSTouchBarItemPriorityHigh);
    popover.setShowsCloseButton(true);

    // SAFETY: `NSPopoverTouchBarItem` implements `showPopover:` accepting an
    // optional sender, and `Drop` clears the trigger's target before release.
    let trigger = unsafe {
        NSButton::buttonWithTitle_target_action(
            title,
            Some(&popover),
            Some(sel!(showPopover:)),
            mtm,
        )
    };
    apply_button_sizing(&trigger, Some(METADATA_TRIGGER_MIN_WIDTH));
    trigger.setEnabled(false);
    popover.setCollapsedRepresentation(&trigger);

    let views: Vec<&NSView> = options.iter().map(|(_, b)| -> &NSView { b }).collect();
    let content_item = make_scrollable_strip_item(mtm, id_popover_content(), &views);
    let sub_bar = NSTouchBar::new(mtm);
    let templates: [&NSTouchBarItem; 1] = [&content_item];
    sub_bar.setTemplateItems(&NSSet::from_slice(&templates));
    let ids: [&NSTouchBarItemIdentifier; 1] = [id_popover_content()];
    sub_bar.setDefaultItemIdentifiers(&NSArray::from_slice(&ids));
    popover.setPopoverTouchBar(&sub_bar);

    PopoverControl {
        popover,
        trigger,
        options,
    }
}

fn make_action_button(
    mtm: MainThreadMarker,
    target: &TouchBarTarget,
    title: &NSString,
    action: Action,
) -> Retained<NSButton> {
    // SAFETY: target implements `pressButton:` accepting &NSButton and is
    // retained by TouchBar until Drop clears every button's target and action.
    let button = unsafe {
        NSButton::buttonWithTitle_target_action(title, Some(target), Some(sel!(pressButton:)), mtm)
    };
    button.setTag(tag_of(action));
    button.setEnabled(false);
    apply_button_sizing(&button, None);
    button
}

fn apply_button_sizing(button: &NSButton, min_width: Option<f64>) {
    button.setTranslatesAutoresizingMaskIntoConstraints(false);
    let fit = button.fittingSize();
    let width = (fit.width + BUTTON_HORIZONTAL_PADDING)
        .ceil()
        .max(min_width.unwrap_or(0.0));
    button
        .widthAnchor()
        .constraintGreaterThanOrEqualToConstant(width)
        .setActive(true);
    button
        .heightAnchor()
        .constraintEqualToConstant(TOUCH_BAR_HEIGHT)
        .setActive(true);
    button.setContentCompressionResistancePriority_forOrientation(
        1000.0,
        NSLayoutConstraintOrientation::Horizontal,
    );
}

fn make_button_item(
    mtm: MainThreadMarker,
    id: &NSTouchBarItemIdentifier,
    button: &NSButton,
) -> Retained<NSCustomTouchBarItem> {
    let item = NSCustomTouchBarItem::initWithIdentifier(mtm.alloc(), id);
    item.setView(button);
    item
}

fn make_stack_item(
    mtm: MainThreadMarker,
    id: &NSTouchBarItemIdentifier,
    views: &[&NSView],
    spacing: f64,
) -> Retained<NSCustomTouchBarItem> {
    let stack = NSStackView::stackViewWithViews(&NSArray::from_slice(views), mtm);
    stack.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
    stack.setSpacing(spacing);
    stack.setTranslatesAutoresizingMaskIntoConstraints(false);
    stack
        .heightAnchor()
        .constraintEqualToConstant(TOUCH_BAR_HEIGHT)
        .setActive(true);

    let item = NSCustomTouchBarItem::initWithIdentifier(mtm.alloc(), id);
    item.setView(&stack);
    item
}

fn make_scrollable_strip_item(
    mtm: MainThreadMarker,
    id: &NSTouchBarItemIdentifier,
    views: &[&NSView],
) -> Retained<NSCustomTouchBarItem> {
    let stack = NSStackView::stackViewWithViews(&NSArray::from_slice(views), mtm);
    stack.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
    stack.setSpacing(8.0);
    stack.setEdgeInsets(NSEdgeInsets {
        top: 0.0,
        left: 2.0,
        bottom: 0.0,
        right: 2.0,
    });
    stack.setTranslatesAutoresizingMaskIntoConstraints(true);
    stack.layoutSubtreeIfNeeded();
    let size = stack.fittingSize();
    stack.setFrame(NSRect::new(
        NSPoint::new(0.0, 0.0),
        NSSize::new(size.width.ceil(), TOUCH_BAR_HEIGHT),
    ));

    let scroll = NSScrollView::initWithFrame(
        mtm.alloc(),
        NSRect::new(
            NSPoint::new(0.0, 0.0),
            NSSize::new(size.width.ceil(), TOUCH_BAR_HEIGHT),
        ),
    );
    scroll.setDrawsBackground(false);
    scroll.setHasHorizontalScroller(false);
    scroll.setHasVerticalScroller(false);
    scroll.setVerticalScrollElasticity(NSScrollElasticity::None);
    scroll.setHorizontalScrollElasticity(NSScrollElasticity::Allowed);
    scroll.setDocumentView(Some(&stack));
    scroll.setTranslatesAutoresizingMaskIntoConstraints(false);
    scroll
        .heightAnchor()
        .constraintEqualToConstant(TOUCH_BAR_HEIGHT)
        .setActive(true);
    // Yield horizontal space to pinned high-priority items (Flag/Rate/Color)
    // and scroll the strip instead of compressing buttons.
    scroll.setContentCompressionResistancePriority_forOrientation(
        250.0,
        NSLayoutConstraintOrientation::Horizontal,
    );
    scroll
        .setContentHuggingPriority_forOrientation(200.0, NSLayoutConstraintOrientation::Horizontal);

    let item = NSCustomTouchBarItem::initWithIdentifier(mtm.alloc(), id);
    item.setView(&scroll);
    item
}

fn update_library_flags(buttons: &[(Flag, Retained<NSButton>)], state: MetadataState) {
    for (flag, button) in buttons {
        button.setEnabled(state.enabled);
        set_button_accent(button, state.flag == Some(*flag));
    }
}

fn update_flag_popover(control: &PopoverControl<Flag>, state: MetadataState) {
    let highlight = state.flag.is_some();
    control.update(state.enabled, state.flag, flag_label(state.flag), highlight);
}

fn update_rating_popover(control: &PopoverControl<u8>, state: MetadataState) {
    let highlight = state.rating.is_some_and(|r| r > 0);
    control.update(
        state.enabled,
        state.rating,
        rating_label(state.rating),
        highlight,
    );
}

fn update_color_popover(control: &PopoverControl<ColorLabel>, state: MetadataState) {
    let highlight = state.label.is_some_and(|l| l != ColorLabel::None);
    control.update(
        state.enabled,
        state.label,
        color_label(state.label),
        highlight,
    );
}

fn update_toggle(button: &NSButton, toggle: Toggle) {
    button.setEnabled(toggle.enabled);
    set_button_accent(button, toggle.active);
}

fn set_button_accent(button: &NSButton, active: bool) {
    if active {
        button.setBezelColor(Some(&NSColor::controlAccentColor()));
    } else {
        button.setBezelColor(None);
    }
}

fn disconnect_button(button: &NSButton) {
    // SAFETY: disconnect weak targets before releasing their owner.
    unsafe {
        button.setTarget(None);
        button.setAction(None);
    }
    button.setEnabled(false);
}

fn flag_label(flag: Option<Flag>) -> &'static NSString {
    match flag {
        Some(Flag::Pick) => ns_string!("Pick"),
        Some(Flag::Reject) => ns_string!("Reject"),
        None => ns_string!("Flag"),
    }
}

fn rating_label(rating: Option<u8>) -> &'static NSString {
    match rating {
        Some(0) => ns_string!("0 ★"),
        Some(1) => ns_string!("1 ★"),
        Some(2) => ns_string!("2 ★"),
        Some(3) => ns_string!("3 ★"),
        Some(4) => ns_string!("4 ★"),
        Some(5) => ns_string!("5 ★"),
        _ => ns_string!("Rate"),
    }
}

fn color_label(label: Option<ColorLabel>) -> &'static NSString {
    match label {
        Some(ColorLabel::Red) => ns_string!("🔴"),
        Some(ColorLabel::Yellow) => ns_string!("🟡"),
        Some(ColorLabel::Green) => ns_string!("🟢"),
        Some(ColorLabel::Blue) => ns_string!("🔵"),
        Some(ColorLabel::Purple) => ns_string!("🟣"),
        Some(ColorLabel::None) | None => ns_string!("Color"),
    }
}

// AppKit objects stay on the UI thread; Editor remains usable in headless tests.
thread_local! {
    static TOUCH_BAR: std::cell::RefCell<Option<TouchBar>> = const { std::cell::RefCell::new(None) };
}

pub(crate) fn install(window: &impl HasWindowHandle, wake: impl Fn() + 'static) -> bool {
    TOUCH_BAR.with_borrow_mut(|bar| {
        if bar.is_none() {
            *bar = TouchBar::install(window, wake);
        }
        bar.is_some()
    })
}

pub(crate) fn take_actions() -> Vec<Action> {
    TOUCH_BAR.with_borrow_mut(|bar| bar.as_mut().map(TouchBar::take_actions).unwrap_or_default())
}

pub(crate) fn update(state: State) {
    TOUCH_BAR.with_borrow_mut(|bar| {
        if let Some(bar) = bar {
            bar.update(state);
        }
    });
}

pub(crate) fn clear() {
    TOUCH_BAR.with_borrow_mut(|bar| {
        bar.take();
    });
}
