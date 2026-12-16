//! The macOS menu bar: one declarative table, built once at launch (JRST-746).
//!
//! `MENUS` is the whole story for adding a menu or an item. Each `Item` pairs a
//! title with a function building the app `Message` its click sends. At launch
//! `install` turns the table into native menus (after the app menu and the Edit
//! menu from `emoji_palette.rs`), then appends the standard Window menu (Minimize,
//! Zoom, Bring All to Front, registered as the app's `windowsMenu`). A click
//! sends the item's index over a channel; `clicks` is a `Subscription::run`
//! stream that maps it back through the table to a `Message`. Nothing polls:
//! the channel only wakes the app when a menu item is actually chosen.
//!
//! # Who owns a shortcut
//!
//! A menu key equivalent is matched by AppKit before winit sees the key press,
//! so it can fire a second time next to `keys.rs`, and it would also swallow
//! the keystroke from a focused Terminal (which gets keys through its own
//! listener). So the rules are:
//!
//! - A shortcut `keys::handle_key_press` already handles (Cmd+W, Cmd+P, Cmd+B,
//!   Cmd+T, Cmd+[ ...) stays owned by `keys.rs`. Its menu item has `key: None`
//!   and shows no shortcut; the click path and the key path never both fire.
//! - A menu-owned shortcut (`key: Some(..)`) is only for a combination that
//!   `keys.rs` does not handle and that always includes Cmd, so a Terminal
//!   never loses plain, Ctrl or Alt keystrokes. The tests enforce both.
//! - The Window menu items (Cmd+M for Minimize) are AppKit-owned and handled
//!   natively; `keys.rs` has no Cmd+M.
//!
//! # Adding a menu or an item
//!
//! Add a `Menu { title, entries: &[...] }` to `MENUS` (or an entry to an
//! existing menu): `Entry::item("Title", || Message::Foo)`, or
//! `Entry::keyed("Title", || Message::Foo, KeyEquiv::cmd("l"))` for a
//! menu-owned shortcut, and `Entry::Separator`. No other code changes.

use crate::app::{Message, TabMessage, View};
use crate::terminal::TerminalMessage;
use iced::futures::stream::BoxStream;
use iced::futures::StreamExt;

/// A menu-owned key equivalent. Cmd is always held.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyEquiv {
    /// The key, lowercase (`"l"`, `","`).
    pub key: &'static str,
    pub shift: bool,
    pub alt: bool,
}

impl KeyEquiv {
    // Kept for future combos keys.rs does not own; no menu item uses them yet.
    #[allow(dead_code)]
    pub const fn cmd(key: &'static str) -> Self {
        Self { key, shift: false, alt: false }
    }

    #[allow(dead_code)]
    pub const fn cmd_shift(key: &'static str) -> Self {
        Self { key, shift: true, alt: false }
    }
}

/// One clickable menu item.
pub struct Item {
    pub title: &'static str,
    /// What the click sends to `update`.
    pub message: fn() -> Message,
    /// Only for shortcuts `keys.rs` does not handle (see the module docs).
    pub key: Option<KeyEquiv>,
}

pub enum Entry {
    Item(Item),
    Separator,
}

impl Entry {
    pub const fn item(title: &'static str, message: fn() -> Message) -> Self {
        Entry::Item(Item { title, message, key: None })
    }

    // Menu-owned shortcut support, reserved for combos keys.rs does not handle; unused today.
    #[allow(dead_code)]
    pub const fn keyed(title: &'static str, message: fn() -> Message, key: KeyEquiv) -> Self {
        Entry::Item(Item { title, message, key: Some(key) })
    }
}

pub struct Menu {
    pub title: &'static str,
    pub entries: &'static [Entry],
}

/// The app's menus, in menu-bar order (after the app and Edit menus, before Window).
pub static MENUS: &[Menu] = &[
    // Every shortcut here is keys.rs's (Cmd+Shift+U, Cmd+Shift+L, Cmd+B, Cmd+J, `,`, `?`), so no item owns a key.
    Menu {
        title: "View",
        entries: &[
            Entry::item("Session Archive", || Message::OpenSessionArchive),
            Entry::item("Claude Panel", || Message::Terminal(TerminalMessage::ToggleClaudePanel)),
            Entry::Separator,
            Entry::item("Toggle Sidebar", || Message::ToggleSidebar),
            Entry::item("Terminal Panel", || Message::Terminal(TerminalMessage::ToggleFocus)),
            Entry::Separator,
            Entry::item("Shortcuts", || Message::OpenShortcuts),
            Entry::item("What\u{2019}s New", || Message::OpenWhatsNew),
            Entry::item("Settings", || Message::OpenSettings),
        ],
    },
    // Every shortcut here is keys.rs's (Cmd+Left, Cmd+], Cmd+[, Cmd+P, Cmd+K, Shift+I), so no item owns a key.
    Menu {
        title: "Go",
        entries: &[
            Entry::item("Back", || Message::NavigateBack),
            Entry::Separator,
            Entry::item("My Issues", || Message::NavigateToView(View::MyIssues)),
            Entry::item("Inbox", || Message::NavigateToView(View::Inbox)),
            Entry::Separator,
            Entry::item("Next Tab", || Message::Tab(TabMessage::Cycle(1))),
            Entry::item("Previous Tab", || Message::Tab(TabMessage::Cycle(-1))),
            Entry::Separator,
            Entry::item("Next Needs-you Terminal", || Message::GoToNextNeedsYouTerminal),
            Entry::item("Command Palette\u{2026}", || Message::OpenCommandPalette),
        ],
    },
    // Items send what the strip's + button and actions menu send, for the focused Pane.
    // A message that does not apply (Split at four Panes, Unsplit with one, no Terminal) is a no-op.
    Menu {
        title: "Terminal",
        entries: &[
            Entry::item("New Terminal", || Message::Terminal(TerminalMessage::New)),
            Entry::item("Split", || Message::Terminal(TerminalMessage::Split)),
            Entry::item("Unsplit", || Message::Terminal(TerminalMessage::Unsplit)),
            Entry::item("Close Pane", || Message::Terminal(TerminalMessage::CloseFocusedPane)),
        ],
    },
];

/// Every item of `menus` in table order. An item's position here is its tag.
fn items(menus: &'static [Menu]) -> impl Iterator<Item = &'static Item> {
    menus.iter().flat_map(|m| m.entries.iter()).filter_map(|e| match e {
        Entry::Item(i) => Some(i),
        Entry::Separator => None,
    })
}

/// The message for the item at `tag` in `menus`.
fn message_in(menus: &'static [Menu], tag: usize) -> Option<Message> {
    items(menus).nth(tag).map(|i| (i.message)())
}

/// The message for the clicked item's tag.
pub fn message_for(tag: usize) -> Option<Message> {
    message_in(MENUS, tag)
}

/// Builds the menus. Call once the event loop is up. Safe to call twice. A no-op off macOS.
pub fn install() {
    #[cfg(target_os = "macos")]
    mac::install();
}

/// One `Message` per menu item click. Never ends; empty off macOS.
pub fn clicks() -> BoxStream<'static, Message> {
    #[cfg(target_os = "macos")]
    if let Some(rx) = mac::take_receiver() {
        return rx.filter_map(|tag| std::future::ready(message_for(tag))).boxed();
    }
    iced::futures::stream::pending().boxed()
}

#[cfg(target_os = "macos")]
mod mac {
    use super::{Entry, Item, KeyEquiv, MENUS};
    use iced::futures::channel::mpsc::{unbounded, UnboundedReceiver, UnboundedSender};
    use objc2::ffi;
    use objc2::rc::Retained;
    use objc2::runtime::{AnyClass, AnyObject, Sel};
    use objc2::{msg_send, sel};
    use objc2_app_kit::{NSApplication, NSEventModifierFlags, NSMenu, NSMenuItem};
    use objc2_foundation::{MainThreadMarker, NSString};
    use std::sync::{Mutex, OnceLock};

    /// NSEventModifierFlagShift | Option | Command.
    const SHIFT: usize = 1 << 17;
    const ALT: usize = 1 << 19;
    const COMMAND: usize = 1 << 20;

    type Channel = (UnboundedSender<usize>, Mutex<Option<UnboundedReceiver<usize>>>);

    /// Made on first use by either side, so install and subscribe run in any order.
    fn channel() -> &'static Channel {
        static CHANNEL: OnceLock<Channel> = OnceLock::new();
        CHANNEL.get_or_init(|| {
            let (tx, rx) = unbounded();
            (tx, Mutex::new(Some(rx)))
        })
    }

    pub fn take_receiver() -> Option<UnboundedReceiver<usize>> {
        channel().1.lock().ok()?.take()
    }

    extern "C" fn clicked(_this: *mut AnyObject, _cmd: Sel, sender: *mut AnyObject) {
        if sender.is_null() {
            return;
        }
        let tag = unsafe { (*sender.cast::<NSMenuItem>()).tag() };
        if tag >= 0 {
            let _ = channel().0.unbounded_send(tag as usize);
        }
    }

    /// The object every table item targets. Leaked on purpose: menu items hold
    /// their target weakly and the menus live as long as the app.
    fn make_target() -> Option<*mut AnyObject> {
        unsafe {
            let ns_object = AnyClass::get("NSObject")?;
            let class = ffi::objc_allocateClassPair(
                ns_object as *const _ as *mut ffi::objc_class,
                c"JaitMenuTarget".as_ptr(),
                0,
            );
            if class.is_null() {
                return None;
            }
            let imp: unsafe extern "C" fn() =
                std::mem::transmute(clicked as extern "C" fn(*mut AnyObject, Sel, *mut AnyObject));
            ffi::class_addMethod(class, sel!(menuItemClicked:).as_ptr(), Some(imp), c"v@:@".as_ptr());
            ffi::objc_registerClassPair(class);
            let target: *mut AnyObject = msg_send![class as *mut AnyObject, new];
            (!target.is_null()).then_some(target)
        }
    }

    pub fn install() {
        static DONE: OnceLock<()> = OnceLock::new();
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        if DONE.get().is_some() {
            return;
        }
        let app = NSApplication::sharedApplication(mtm);
        let Some(main_menu) = (unsafe { app.mainMenu() }) else {
            return;
        };
        if let Some(target) = make_target() {
            // Only now is the install known to have a target, so a failure above can retry.
            let _ = DONE.set(());
            let mut tag = 0isize;
            for menu in MENUS {
                let ns_menu = new_menu(mtm, menu.title);
                for entry in menu.entries {
                    match entry {
                        Entry::Separator => ns_menu.addItem(&*NSMenuItem::separatorItem(mtm)),
                        Entry::Item(item) => {
                            ns_menu.addItem(&table_item(mtm, item, target, tag));
                            tag += 1;
                        }
                    }
                }
                main_menu.addItem(&bar_item(mtm, menu.title, &ns_menu));
            }
        }
        add_window_menu(mtm, &app, &main_menu);
    }

    fn new_menu(mtm: MainThreadMarker, title: &str) -> Retained<NSMenu> {
        unsafe { NSMenu::initWithTitle(mtm.alloc(), &NSString::from_str(title)) }
    }

    /// The menu bar entry that holds `menu`.
    fn bar_item(mtm: MainThreadMarker, title: &str, menu: &NSMenu) -> Retained<NSMenuItem> {
        let item = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                mtm.alloc(),
                &NSString::from_str(title),
                None,
                &NSString::from_str(""),
            )
        };
        item.setSubmenu(Some(menu));
        item
    }

    fn table_item(mtm: MainThreadMarker, item: &Item, target: *mut AnyObject, tag: isize) -> Retained<NSMenuItem> {
        let key = item.key.map_or("", |k| k.key);
        let ns_item = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                mtm.alloc(),
                &NSString::from_str(item.title),
                Some(sel!(menuItemClicked:)),
                &NSString::from_str(key),
            )
        };
        unsafe {
            ns_item.setTarget(Some(&*target));
            ns_item.setTag(tag);
            if let Some(k) = item.key {
                ns_item.setKeyEquivalentModifierMask(NSEventModifierFlags(mask(k)));
            }
        }
        ns_item
    }

    fn mask(k: KeyEquiv) -> usize {
        COMMAND | if k.shift { SHIFT } else { 0 } | if k.alt { ALT } else { 0 }
    }

    /// The standard Window menu: AppKit's own actions, answered by the key window.
    fn add_window_menu(mtm: MainThreadMarker, app: &NSApplication, main_menu: &NSMenu) {
        let window_menu = new_menu(mtm, "Window");
        let add = |title: &str, action: Sel, key: &str| {
            let item = unsafe {
                NSMenuItem::initWithTitle_action_keyEquivalent(
                    mtm.alloc(),
                    &NSString::from_str(title),
                    Some(action),
                    &NSString::from_str(key),
                )
            };
            window_menu.addItem(&item);
        };
        add("Minimize", sel!(performMiniaturize:), "m");
        add("Zoom", sel!(performZoom:), "");
        window_menu.addItem(&*NSMenuItem::separatorItem(mtm));
        add("Bring All to Front", sel!(arrangeInFront:), "");
        main_menu.addItem(&bar_item(mtm, "Window", &window_menu));
        unsafe {
            let _: () = msg_send![app, setWindowsMenu: &*window_menu];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::keyboard::{Key, Modifiers};

    static TEST_MENUS: &[Menu] = &[
        Menu {
            title: "A",
            entries: &[
                Entry::item("first", || Message::OpenCommandPalette),
                Entry::Separator,
                Entry::item("second", || Message::ToggleSidebar),
            ],
        },
        Menu { title: "B", entries: &[Entry::item("third", || Message::CloseModal)] },
    ];

    #[test]
    fn a_click_maps_to_its_items_message_across_menus_and_separators() {
        assert!(matches!(message_in(TEST_MENUS, 0), Some(Message::OpenCommandPalette)));
        assert!(matches!(message_in(TEST_MENUS, 1), Some(Message::ToggleSidebar)));
        assert!(matches!(message_in(TEST_MENUS, 2), Some(Message::CloseModal)));
        assert!(message_in(TEST_MENUS, 3).is_none());
    }

    /// The message of the item titled `title` in the menu titled `menu`.
    fn click(menu: &str, title: &str) -> Message {
        let m = MENUS.iter().find(|m| m.title == menu).expect("menu");
        m.entries
            .iter()
            .find_map(|e| match e {
                Entry::Item(i) if i.title == title => Some((i.message)()),
                _ => None,
            })
            .expect("item")
    }

    #[test]
    fn go_menu_items_send_the_messages_of_their_shortcuts_and_sidebar_entries() {
        assert!(matches!(click("Go", "Back"), Message::NavigateBack));
        assert!(matches!(click("Go", "My Issues"), Message::NavigateToView(View::MyIssues)));
        assert!(matches!(click("Go", "Inbox"), Message::NavigateToView(View::Inbox)));
        assert!(matches!(click("Go", "Next Tab"), Message::Tab(TabMessage::Cycle(1))));
        assert!(matches!(click("Go", "Previous Tab"), Message::Tab(TabMessage::Cycle(-1))));
        assert!(matches!(click("Go", "Next Needs-you Terminal"), Message::GoToNextNeedsYouTerminal));
        assert!(matches!(click("Go", "Command Palette\u{2026}"), Message::OpenCommandPalette));
    }

    #[test]
    fn terminal_menu_items_send_the_strips_messages() {
        use crate::terminal::TerminalMessage as T;
        assert!(matches!(click("Terminal", "New Terminal"), Message::Terminal(T::New)));
        assert!(matches!(click("Terminal", "Split"), Message::Terminal(T::Split)));
        assert!(matches!(click("Terminal", "Unsplit"), Message::Terminal(T::Unsplit)));
        assert!(matches!(click("Terminal", "Close Pane"), Message::Terminal(T::CloseFocusedPane)));
    }

    #[test]
    fn view_menu_items_send_their_shortcuts_messages() {
        use crate::terminal::TerminalMessage as T;
        assert!(matches!(click("View", "Session Archive"), Message::OpenSessionArchive));
        assert!(matches!(click("View", "Claude Panel"), Message::Terminal(T::ToggleClaudePanel)));
        assert!(matches!(click("View", "Toggle Sidebar"), Message::ToggleSidebar));
        assert!(matches!(click("View", "Terminal Panel"), Message::Terminal(T::ToggleFocus)));
        assert!(matches!(click("View", "Shortcuts"), Message::OpenShortcuts));
        assert!(matches!(click("View", "What\u{2019}s New"), Message::OpenWhatsNew));
        assert!(matches!(click("View", "Settings"), Message::OpenSettings));
    }

    #[test]
    fn menus_read_view_go_terminal_with_no_debug_menu() {
        let titles: Vec<_> = MENUS.iter().map(|m| m.title).collect();
        assert_eq!(titles, ["View", "Go", "Terminal"]);
    }

    #[test]
    fn no_menu_currently_owns_a_shortcut() {
        assert!(MENUS.iter().all(|m| m.entries.iter().all(|e| match e {
            Entry::Separator => true,
            Entry::Item(i) => i.key.is_none(),
        })));
    }

    #[test]
    fn every_real_item_builds_a_message() {
        for tag in 0..items(MENUS).count() {
            assert!(message_for(tag).is_some());
        }
    }

    /// A menu-owned shortcut must not also be a `keys.rs` shortcut (it would
    /// fire twice), and it must hold Cmd (a Terminal keeps plain/Ctrl/Alt keys).
    #[test]
    fn menu_owned_shortcuts_never_collide_with_keys_rs() {
        for item in items(MENUS).filter(|i| i.key.is_some()) {
            let k = item.key.unwrap();
            let mut mods = Modifiers::COMMAND;
            if k.shift {
                mods |= Modifiers::SHIFT;
            }
            if k.alt {
                mods |= Modifiers::ALT;
            }
            for (modal, palette) in [(false, false), (true, false), (true, true)] {
                for board in [true, false] {
                    let key = Key::Character(k.key.into());
                    assert!(
                        crate::keys::handle_key_press(key, mods, modal, palette, board).is_none(),
                        "{} ({}) is already handled in keys.rs",
                        item.title,
                        k.key
                    );
                }
            }
        }
    }

    #[test]
    fn the_shortcuts_keys_rs_owns_have_no_menu_equivalent() {
        // Cmd+W, Cmd+P, Cmd+B fire once only if no table item claims them.
        for key in ["w", "p", "b", "t", "k", "f", "j", "[", "]"] {
            assert!(
                items(MENUS).all(|i| i.key.map_or(true, |k| k.key != key || k.shift)),
                "Cmd+{key} is keys.rs's"
            );
        }
    }

    #[test]
    fn keys_rs_handles_the_shortcuts_the_menu_leaves_to_it() {
        for key in ["w", "p", "b"] {
            assert!(crate::keys::handle_key_press(
                Key::Character(key.into()),
                Modifiers::COMMAND,
                false,
                false,
                true
            )
            .is_some());
        }
        // Window menu's Minimize (Cmd+M) is AppKit's and unhandled here.
        assert!(crate::keys::handle_key_press(Key::Character("m".into()), Modifiers::COMMAND, false, false, true)
            .is_none());
    }
}
