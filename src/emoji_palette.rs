//! macOS Emoji & Symbols (the Character Viewer) in every text field (JRST-463).
//!
//! Two gaps kept it from working:
//!
//! - **No way to open it.** Ctrl+Cmd+Space is the key equivalent of an
//!   "Emoji & Symbols" item in a native app's Edit menu. winit's default menu
//!   bar has only the app menu, so the shortcut did nothing. `install` adds an
//!   Edit menu holding that one item (`orderFrontCharacterPalette:`, which
//!   NSApplication answers). It adds no Cut/Copy/Paste items: their key
//!   equivalents would sit in front of iced's own handling of those keys.
//!
//! - **What it inserts was dropped.** The viewer sends its character to
//!   winit's view as a bare `insertText:replacementRange:`, with no key press and
//!   no IME marked text. winit turns `insertText:` into an `Ime::Commit` only
//!   while marked text is showing, so the character went nowhere. `install`
//!   wraps that method: when it arrives outside a key press with no marked
//!   text, the wrapper first marks the string, then lets winit commit it, then
//!   clears the marked text again. iced delivers the commit to whichever
//!   `text_input` or `text_editor` has focus, as a paste, so every field gets it
//!   (and an editor's undo history records it) with no per-field code.
//!
//! Typing, dead keys and IMEs (Japanese, Pinyin...) are untouched: typing
//! reaches `insertText:` inside `keyDown:`, and an IME's marked text is already
//! showing, and both still go straight to winit's own method.

/// Adds the Edit → Emoji & Symbols menu item and lets the viewer's characters
/// reach the focused field. Call once the event loop is up (the main menu and
/// the view class exist then). Safe to call more than once. A no-op off macOS.
pub fn install() {
    #[cfg(target_os = "macos")]
    mac::install();
}

#[cfg(target_os = "macos")]
mod mac {
    use objc2::ffi;
    use objc2::rc::Retained;
    use objc2::runtime::{AnyClass, AnyObject, Sel};
    use objc2::{msg_send, sel};
    use objc2_app_kit::{NSApplication, NSMenu, NSMenuItem};
    use objc2_foundation::{MainThreadMarker, NSString};
    use std::sync::OnceLock;

    /// NSRange, laid out for calling winit's method implementations directly.
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Range {
        location: usize,
        length: usize,
    }

    /// NSNotFound, as a replacement range: "replace the current selection".
    const NOT_FOUND: usize = isize::MAX as usize;
    /// NSEventTypeKeyDown.
    const KEY_DOWN: usize = 10;
    /// NSEventModifierFlagControl | NSEventModifierFlagCommand.
    const CTRL_CMD: usize = (1 << 18) | (1 << 20);

    type InsertText = unsafe extern "C" fn(*mut AnyObject, Sel, *mut AnyObject, Range);
    type SetMarkedText = unsafe extern "C" fn(*mut AnyObject, Sel, *mut AnyObject, Range, Range);

    /// winit's own `insertText:replacementRange:` and `setMarkedText:...`.
    struct Originals {
        insert_text: InsertText,
        set_marked_text: SetMarkedText,
    }

    static ORIGINALS: OnceLock<Originals> = OnceLock::new();

    pub fn install() {
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        add_menu_item(mtm);
        wrap_insert_text();
    }

    fn add_menu_item(mtm: MainThreadMarker) {
        let app = NSApplication::sharedApplication(mtm);
        let Some(main_menu) = (unsafe { app.mainMenu() }) else {
            return;
        };
        let action = sel!(orderFrontCharacterPalette:);
        if menu_has_action(&main_menu, action) {
            return;
        }

        let edit_title = NSString::from_str("Edit");
        let edit_menu = unsafe { NSMenu::initWithTitle(mtm.alloc(), &edit_title) };
        let item = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                mtm.alloc(),
                &NSString::from_str("Emoji & Symbols"),
                Some(action),
                &NSString::from_str(" "),
            )
        };
        let _: () = unsafe { msg_send![&item, setKeyEquivalentModifierMask: CTRL_CMD] };
        edit_menu.addItem(&item);

        let edit_item = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                mtm.alloc(),
                &edit_title,
                None,
                &NSString::from_str(""),
            )
        };
        edit_item.setSubmenu(Some(&edit_menu));
        // Right after the app menu, where macOS users expect Edit.
        unsafe {
            let at = main_menu.numberOfItems().min(1);
            main_menu.insertItem_atIndex(&edit_item, at);
        }
    }

    /// Whether `menu` (or a submenu) already has an item sending `action`, so a
    /// second `install` (or AppKit's own Edit-menu additions) adds no duplicate.
    fn menu_has_action(menu: &NSMenu, action: Sel) -> bool {
        let items: Retained<objc2_foundation::NSArray<NSMenuItem>> = unsafe { menu.itemArray() };
        items.iter().any(|item| {
            let sends = unsafe { item.action() } == Some(action);
            sends || unsafe { item.submenu() }.is_some_and(|sub| menu_has_action(&sub, action))
        })
    }


    fn wrap_insert_text() {
        if ORIGINALS.get().is_some() {
            return;
        }
        let Some(class) = AnyClass::get("WinitView") else {
            return;
        };
        let class = class as *const AnyClass as *const ffi::objc_class;
        unsafe {
            let insert = ffi::class_getInstanceMethod(class, sel!(insertText:replacementRange:).as_ptr());
            let marked =
                ffi::class_getInstanceMethod(class, sel!(setMarkedText:selectedRange:replacementRange:).as_ptr());
            if insert.is_null() || marked.is_null() {
                return;
            }
            let (Some(insert_imp), Some(marked_imp)) =
                (ffi::method_getImplementation(insert), ffi::method_getImplementation(marked))
            else {
                return;
            };
            let originals = Originals {
                insert_text: std::mem::transmute::<unsafe extern "C" fn(), InsertText>(insert_imp),
                set_marked_text: std::mem::transmute::<unsafe extern "C" fn(), SetMarkedText>(marked_imp),
            };
            if ORIGINALS.set(originals).is_err() {
                return;
            }
            let ours: unsafe extern "C" fn() =
                std::mem::transmute::<InsertText, unsafe extern "C" fn()>(insert_text as InsertText);
            ffi::method_setImplementation(insert as *mut _, Some(ours));
        }
    }

    /// Our `insertText:replacementRange:` on winit's view.
    unsafe extern "C" fn insert_text(this: *mut AnyObject, cmd: Sel, string: *mut AnyObject, range: Range) {
        let Some(o) = ORIGINALS.get() else {
            return;
        };
        let has_marked: bool = msg_send![this, hasMarkedText];
        if has_marked || in_key_down() || string.is_null() {
            return (o.insert_text)(this, cmd, string, range);
        }
        let len: usize = msg_send![string, length];
        if len == 0 {
            return (o.insert_text)(this, cmd, string, range);
        }
        let marked_sel = sel!(setMarkedText:selectedRange:replacementRange:);
        let nowhere = Range { location: NOT_FOUND, length: 0 };
        // Mark it, so winit's insertText: commits it...
        (o.set_marked_text)(this, marked_sel, string, Range { location: len, length: 0 }, nowhere);
        (o.insert_text)(this, cmd, string, range);
        // ...then clear the mark, which puts winit's IME state back to ground
        // so the next key press is delivered as usual.
        let empty = NSString::from_str("");
        let empty = Retained::as_ptr(&empty) as *mut AnyObject;
        (o.set_marked_text)(this, marked_sel, empty, Range { location: 0, length: 0 }, nowhere);
    }

    /// Whether the event being handled is a key press: then `insertText:` is
    /// ordinary typing, which winit already turns into key events.
    unsafe fn in_key_down() -> bool {
        let Some(mtm) = MainThreadMarker::new() else {
            return true;
        };
        let app = NSApplication::sharedApplication(mtm);
        let event: *mut AnyObject = msg_send![&app, currentEvent];
        if event.is_null() {
            return false;
        }
        let kind: usize = msg_send![event, type];
        kind == KEY_DOWN
    }
}
