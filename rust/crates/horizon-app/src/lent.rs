//! The machine of the scripts, while the window has the thread.
use hidl_runtime::vm::Vm;
use std::cell::RefCell;
use std::rc::Rc;

/// The window is a scene that the engine owns, and it calls scripts. So the machine is put here for as long as the program waits, and
/// another one that has nothing in it stands in its place meanwhile.
#[derive(Clone)]
pub struct Lent(Rc<RefCell<Vm>>);

impl Lent {
    pub fn new() -> Result<Self, String> {
        let nothing = hidl_compiler::compile(&[], hidl_compiler::Profile::Dev);
        Vm::load(nothing).map(|vm| Self(Rc::new(RefCell::new(vm)))).map_err(|why| why.to_string())
    }

    pub fn during<R>(&self, vm: &mut Vm, f: impl FnOnce() -> R) -> R {
        std::mem::swap(vm, &mut self.0.borrow_mut());
        let given = f();
        std::mem::swap(vm, &mut self.0.borrow_mut());
        given
    }

    pub fn with<R>(&self, f: impl FnOnce(&mut Vm) -> R) -> R {
        f(&mut self.0.borrow_mut())
    }
}
