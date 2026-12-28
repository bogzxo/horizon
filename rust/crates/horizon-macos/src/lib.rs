//! What macOS asks of the program itself and not of one of its windows: to quit, and to open files it was given.
//!
//! `winit` has a delegate at the application that hears neither. Quit in its menu, Cmd+Q and Quit in the Dock then end
//! the program on the spot, with no question about unsaved work, and a file opened with the program or dropped on its
//! icon goes nowhere. `winit` insists on its own delegate, so what is missing is added to that one.
//!
//! And [`text`] is for what is typed without a key, such as an emoji out of the system's window for them.
//!
//! Elsewhere the crate is empty.
#![cfg(target_os = "macos")]

pub mod text;

use objc2::{
    MainThreadMarker,
    ffi::class_addMethod,
    runtime::{AnyClass, AnyObject, Imp, Sel},
    sel,
};
use objc2_app_kit::NSApplication;
use objc2_foundation::{NSArray, NSDictionary, NSString, NSURL, NSUserDefaults, ns_string};
use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};

/// Something the system asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Asked {
    /// The program is to quit. It goes on until it does so itself, so it can ask about unsaved work first.
    Quit,
    /// Files and folders to open, from "Open With", the Dock or `open`.
    Open(Vec<PathBuf>),
    /// Text for the view at this address, and no key was pressed for it.
    Type { view: usize, text: String },
}

type Tell = Box<dyn Fn(Asked) + Send>;

static TELL: Mutex<Option<Tell>> = Mutex::new(None);

/// Whether somebody was there to hear it.
fn tell(asked: Asked) -> bool {
    let tell = TELL.lock().unwrap_or_else(PoisonError::into_inner);
    tell.as_ref().map(|tell| tell(asked)).is_some()
}

const TERMINATE_CANCEL: usize = 0;
const TERMINATE_NOW: usize = 1;

extern "C-unwind" fn should_terminate(_: &AnyObject, _: Sel, _: &AnyObject) -> usize {
    if tell(Asked::Quit) { TERMINATE_CANCEL } else { TERMINATE_NOW }
}

extern "C-unwind" fn open_urls(_: &AnyObject, _: Sel, _: &AnyObject, urls: &NSArray<NSURL>) {
    let files: Vec<_> = urls.iter().filter_map(|url| url.to_file_path()).collect();
    if !files.is_empty() {
        tell(Asked::Open(files));
    }
}

/// Hands what the system asks for to `heard`, on the main thread and in the middle of an event, so it had better only
/// pass it on. To be called after the event loop is made and before it runs. `false` when that is not where it is.
pub fn listen(heard: impl Fn(Asked) + Send + 'static) -> bool {
    let (Some(main), Some(delegate)) = (MainThreadMarker::new(), AnyClass::get(c"WinitApplicationDelegate")) else {
        return false;
    };
    *TELL.lock().unwrap_or_else(PoisonError::into_inner) = Some(Box::new(heard));
    add_methods(delegate);
    // What a delegate answers to is looked up when it is set.
    let app = NSApplication::sharedApplication(main);
    app.setDelegate(app.delegate().as_deref());
    arguments_are_not_files();
    true
}

/// Gives the program and all it starts another `PATH`. To be called first in `main`.
#[allow(unsafe_code)]
pub fn set_path(path: &std::ffi::OsStr) {
    // SAFETY: Nobody else reads or changes the environment meanwhile: it is the start of the program, where the only
    // thread besides this one can be one that waits for what the shell prints.
    unsafe { std::env::set_var("PATH", path) };
}

#[allow(unsafe_code)]
fn add_methods(delegate: &AnyClass) {
    let class = std::ptr::from_ref(delegate).cast_mut();
    // SAFETY: The class is registered and never goes away. Each function has the arguments and the result that its
    // encoding says and that `NSApplicationDelegate` declares for the selector: the reply is an NSUInteger (Q), the
    // receiver, the application and the array are objects that live through the call (@), and Objective-C may unwind
    // through both. A method that is there already stays, and the call says so without changing anything.
    unsafe {
        class_addMethod(
            class,
            sel!(applicationShouldTerminate:),
            std::mem::transmute::<extern "C-unwind" fn(&AnyObject, Sel, &AnyObject) -> usize, Imp>(should_terminate),
            c"Q@:@".as_ptr(),
        );
        class_addMethod(
            class,
            sel!(application:openURLs:),
            std::mem::transmute::<extern "C-unwind" fn(&AnyObject, Sel, &AnyObject, &NSArray<NSURL>), Imp>(open_urls),
            c"v@:@@".as_ptr(),
        );
    }
}

/// The system takes words on the command line for files to open once a program can open any. A program reads its own
/// command line. The setting is one for this run and is not kept.
#[allow(unsafe_code)]
fn arguments_are_not_files() {
    let no: &AnyObject = ns_string!("NO");
    let key: &NSString = ns_string!("NSTreatUnknownArgumentsAsOpen");
    let ours = NSDictionary::from_slices(&[key], &[no]);
    // SAFETY: Defaults are strings with property lists, and a string is one.
    unsafe { NSUserDefaults::standardUserDefaults().registerDefaults(&ours) };
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2::runtime::NSObject;
    use std::sync::{Arc, MutexGuard};

    static TURN: Mutex<()> = Mutex::new(());

    /// `heard` hears what is told until the turn is over.
    pub(crate) fn hear(heard: impl Fn(Asked) + Send + 'static) -> MutexGuard<'static, ()> {
        let turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
        *TELL.lock().unwrap() = Some(Box::new(heard));
        turn
    }

    #[test]
    fn the_system_asks_and_the_program_goes_on() {
        let heard = Arc::new(Mutex::new(Vec::new()));
        let at = NSObject::new();
        let to = heard.clone();
        let _turn = hear(move |asked| to.lock().unwrap().push(asked));
        // The methods as the system calls them, on a class of our own instead of `winit`'s.
        let class = objc2::runtime::ClassBuilder::new(c"HorizonDelegateTest", NSObject::class_()).unwrap().register();
        add_methods(class);
        let (reply, name) = ask(class, &at);
        assert_eq!(reply, TERMINATE_CANCEL);
        assert_eq!(*heard.lock().unwrap(), [Asked::Quit, Asked::Open(vec![PathBuf::from(name)])]);
    }

    trait Class {
        fn class_() -> &'static AnyClass;
    }
    impl Class for NSObject {
        fn class_() -> &'static AnyClass {
            use objc2::ClassType;
            NSObject::class()
        }
    }

    #[allow(unsafe_code)]
    fn ask(class: &AnyClass, app: &NSObject) -> (usize, &'static str) {
        use objc2::{msg_send, rc::Retained};
        // The system takes a letter with its dots apart, whatever way the name came in.
        let name = "/a folder/gro\u{308}ße 1.rs";
        let urls = NSArray::from_retained_slice(&[NSURL::fileURLWithPath(&NSString::from_str(name))]);
        // SAFETY: Both selectors were added with these arguments and results.
        unsafe {
            let delegate: Retained<NSObject> = msg_send![class, new];
            let reply = msg_send![&delegate, applicationShouldTerminate: app];
            let () = msg_send![&delegate, application: app, openURLs: &*urls];
            (reply, name)
        }
    }
}
