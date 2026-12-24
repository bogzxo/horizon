//! Text that no key typed: an emoji or a sign out of the system's window for them, what is dictated, and what an
//! input method puts in on its own.
//!
//! `winit`'s view hears all text and passes on only what ends a composition. The text of a key it can leave out, it
//! tells the key. The rest is lost there, so what it leaves out is told from here.

use crate::{Asked, tell};
use objc2::{
    MainThreadMarker, msg_send,
    runtime::{AnyClass, AnyObject, Imp, Sel},
    sel,
};
use objc2_app_kit::{NSApplication, NSEventModifierFlags};
use objc2_foundation::{NSAttributedString, NSRange, NSString, ns_string};
use std::{cell::Cell, sync::OnceLock};

type KeyDown = extern "C-unwind" fn(&AnyObject, Sel, &AnyObject);
type InsertText = extern "C-unwind" fn(&AnyObject, Sel, &AnyObject, NSRange);

/// `winit`'s own two methods.
static BEFORE: OnceLock<(KeyDown, InsertText)> = OnceLock::new();

thread_local! {
    /// A key is being handled, so `winit` tells what it types.
    static KEY: Cell<bool> = const { Cell::new(false) };
}

extern "C-unwind" fn key_down(view: &AnyObject, method: Sel, event: &AnyObject) {
    struct Done(bool);
    impl Drop for Done {
        fn drop(&mut self) {
            KEY.set(self.0);
        }
    }
    let _done = Done(KEY.replace(true));
    if let Some((before, _)) = BEFORE.get() {
        before(view, method, event);
    }
}

extern "C-unwind" fn insert_text(view: &AnyObject, method: Sel, text: &AnyObject, range: NSRange) {
    let left_out = !KEY.get() && !composes(view);
    if let Some((_, before)) = BEFORE.get() {
        before(view, method, text, range);
    }
    if left_out && let Some(text) = string_of(text) {
        tell(Asked::Type { view: std::ptr::from_ref(view).addr(), text });
    }
}

#[allow(unsafe_code)]
fn composes(view: &AnyObject) -> bool {
    // SAFETY: The view takes text, so it is an NSTextInputClient and has this, without arguments and with a BOOL.
    unsafe { msg_send![view, hasMarkedText] }
}

fn string_of(text: &AnyObject) -> Option<String> {
    let text = if let Some(text) = text.downcast_ref::<NSAttributedString>() {
        text.string().to_string()
    } else {
        text.downcast_ref::<NSString>()?.to_string()
    };
    let text: String = text.chars().filter(|c| !c.is_control()).collect();
    (!text.is_empty()).then_some(text)
}

/// To be called with the first window, whose view is of the class this is about. Later calls do nothing.
pub fn listen() {
    if let Some(view) = AnyClass::get(c"WinitView") {
        replace_methods(view);
    }
}

#[allow(unsafe_code)]
fn replace_methods(view: &AnyClass) {
    let methods = (view.instance_method(sel!(keyDown:)), view.instance_method(sel!(insertText:replacementRange:)));
    let (Some(on_key), Some(on_text)) = methods else { return };
    // SAFETY: Both selectors are AppKit's and have these arguments and no result wherever they stand, so the functions
    // there and the ones put in their place have these types. The old ones are kept before the new ones, which call
    // them, can run: both are called on the main thread, where this is as well.
    unsafe {
        let before = (
            std::mem::transmute::<Imp, KeyDown>(on_key.implementation()),
            std::mem::transmute::<Imp, InsertText>(on_text.implementation()),
        );
        if BEFORE.set(before).is_ok() {
            on_key.set_implementation(std::mem::transmute::<KeyDown, Imp>(key_down));
            on_text.set_implementation(std::mem::transmute::<InsertText, Imp>(insert_text));
        }
    }
}

/// Puts the system's window for emoji and signs into the program's menu, with the keys it has in every program.
#[allow(unsafe_code)]
pub fn offer_emoji() {
    let Some(main) = MainThreadMarker::new() else { return };
    let menu = NSApplication::sharedApplication(main).mainMenu();
    let Some(menu) = menu.and_then(|bar| bar.itemAtIndex(0)).and_then(|first| first.submenu()) else {
        return;
    };
    let title = ns_string!("Emoji & Symbols");
    if menu.indexOfItemWithTitle(title) >= 0 {
        return;
    }
    // Under About and the line below it.
    let at = menu.numberOfItems().min(2);
    // SAFETY: NSApplication has the method, and takes any sender.
    let item = unsafe {
        menu.insertItemWithTitle_action_keyEquivalent_atIndex(
            title,
            Some(sel!(orderFrontCharacterPalette:)),
            ns_string!(" "),
            at,
        )
    };
    item.setKeyEquivalentModifierMask(NSEventModifierFlags::Control | NSEventModifierFlags::Command);
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2::runtime::{Bool, ClassBuilder, NSObject};
    use objc2::{ClassType, rc::Retained};
    use std::sync::{Arc, Mutex};

    static COMPOSES: Mutex<bool> = Mutex::new(false);

    extern "C-unwind" fn has_marked_text(_: &AnyObject, _: Sel) -> Bool {
        Bool::new(*COMPOSES.lock().unwrap())
    }
    extern "C-unwind" fn old_insert(_: &AnyObject, _: Sel, _: &AnyObject, _: NSRange) {}
    /// As `winit` does, which has the text of a key put in while the key is handled.
    #[allow(unsafe_code)]
    extern "C-unwind" fn old_key(view: &AnyObject, _: Sel, _: &AnyObject) {
        // SAFETY: The method is on the class below with these arguments.
        unsafe {
            let () = msg_send![view, insertText: ns_string!("a"), replacementRange: NSRange::new(0, 0)];
        }
    }

    #[test]
    #[allow(unsafe_code)]
    fn an_emoji_is_text_and_the_text_of_a_key_comes_once() {
        let heard = Arc::new(Mutex::new(Vec::new()));
        let to = heard.clone();
        let _turn = crate::tests::hear(move |asked| to.lock().unwrap().push(asked));
        let mut class = ClassBuilder::new(c"HorizonViewTest", NSObject::class()).unwrap();
        // SAFETY: The functions have the arguments of their selectors.
        unsafe {
            class.add_method(sel!(hasMarkedText), has_marked_text as extern "C-unwind" fn(_, _) -> _);
            class.add_method(sel!(keyDown:), old_key as extern "C-unwind" fn(_, _, _));
            class.add_method(sel!(insertText:replacementRange:), old_insert as extern "C-unwind" fn(_, _, _, _));
        }
        let class = class.register();
        replace_methods(class);
        // SAFETY: These are the methods from above.
        let view: Retained<NSObject> = unsafe { msg_send![class, new] };
        let put = |text: &str| unsafe {
            let () = msg_send![&view, insertText: &*NSString::from_str(text), replacementRange: NSRange::new(0, 0)];
        };
        put("\u{1f980}");
        let () = unsafe { msg_send![&view, keyDown: &*view] };
        put("\r");
        *COMPOSES.lock().unwrap() = true;
        put("\u{e9}");
        let at = Retained::as_ptr(&view).addr();
        assert_eq!(*heard.lock().unwrap(), [Asked::Type { view: at, text: "\u{1f980}".into() }]);
    }
}
