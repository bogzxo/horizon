//! `on change health(old) { }` for what the host itself sets in a script: a tween, or a value that an editor gives to a game
//! that runs. An assignment of a script calls its hook at once. What the host sets waits for the scripts of the tick, and the
//! prelude keeps it until then, so that going back finds it as well.
use hidl_compiler::bytecode::CHANGE;
use hidl_runtime::{Handle, Object, Text, Trap, Value};

use super::{GameplayHost, Halt, stops::Todo};

/// A variable that a script has a hook for, with the value it had.
pub(super) type Changed = (Handle<Object>, Text, Value);

/// The field in which an object keeps what an assignment to `variable` calls.
pub(super) fn hook_of(variable: &str) -> Text {
    format!("{CHANGE}{variable}").as_str().into()
}

impl GameplayHost {
    /// Remembers variables that have another value from the host now. One that is among them already keeps the value it had
    /// first, so that its hook runs once.
    pub(super) fn note_changes(&mut self, new: Vec<Changed>) -> Result<(), Trap> {
        if new.is_empty() {
            return Ok(());
        }
        let wanted = self.globals.asked.changes;
        let mut all = match *self.vm.global(wanted)? {
            Value::List(list) => self.vm.heap().list(list)?.to_vec(),
            _ => vec![],
        };
        for (object, name, before) in new {
            let (object, name) = (Value::Object(object), Value::Text(name));
            if !all.chunks_exact(3).any(|known| known[0] == object && known[1] == name) {
                all.extend([object, name, before]);
            }
        }
        let all = self.vm.heap_mut().list_from(all)?;
        self.vm.set_global(wanted, Value::List(all))
    }

    /// Takes the first of them.
    fn next_change(&mut self) -> Result<Option<Changed>, Trap> {
        let wanted = self.globals.asked.changes;
        let Value::List(list) = *self.vm.global(wanted)? else { return Ok(None) };
        let all = self.vm.heap().list(list)?.to_vec();
        let (Some(&[Value::Object(object), Value::Text(ref name), ref before]), rest) = (all.first_chunk::<3>(), all.get(3..)) else {
            self.vm.set_global(wanted, Value::Null)?;
            return Ok(None);
        };
        let first = (object, name.clone(), before.clone());
        let rest = match rest {
            Some(rest) if !rest.is_empty() => Value::List(self.vm.heap_mut().list_from(rest.to_vec())?),
            _ => Value::Null,
        };
        self.vm.set_global(wanted, rest)?;
        Ok(Some(first))
    }

    /// Calls the hooks of all that the host changed since the last time.
    pub(super) fn tell_changes(&mut self) -> Result<(), Halt> {
        loop {
            let next = self.next_change();
            let Some((object, name, before)) = self.trap(next, "on change", None)? else { return Ok(()) };
            let Ok(fields) = self.vm.heap().object(object) else { continue };
            let hook = fields.get(hook_of(name.as_str()).as_str());
            let (Some(&Value::Closure(hook)), Some(now)) = (hook, fields.get(name.as_str())) else { continue };
            // An editor may have put the old value back.
            if self.vm.unchanged(&before, now).unwrap_or(false) {
                continue;
            }
            let owner = self.state.instances.iter().find(|instance| instance.object == Value::Object(object));
            let owner = owner.map(|instance| (instance.id, instance.entity));
            let ran = self.enter("on change", owner, |vm| vm.call_closure(hook, &[before]));
            self.or_later(ran.map(drop), || Todo::Changes)?;
        }
    }
}
