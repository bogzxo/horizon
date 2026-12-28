//! The buttons of the actions, which a player can change: `input.rebind(jump, button)`.
//!
//! The scripts have them in a variable of the prelude, by action and as a `project.hor` would write them: `jump` with
//! `Space, Pad.A`. So `input.buttons_of` knows a change at once, and going back in time takes it along. Those that differ
//! from the project's own are kept beside the saved game, which can be deleted without them.

use std::cell::RefCell;

use hidl_compiler::packages::{self, Action, Button};
use hidl_runtime::{Map, bindings::Error};

use super::*;

pub(super) const FILE: &str = "options.json";
/// What only the prelude calls.
pub(super) const NAMES: [&str; 3] = ["__buttons", "__rebound", "__reset"];
/// They follow the mouse, and no button does anything for them.
const WITHOUT: [&str; 4] = ["look_x", "look_y", "pointer_x", "pointer_y"];

/// Each action with its buttons. The way back of one with two ways has a minus before its name, such as `-move_x`.
type Buttons = BTreeMap<String, String>;

#[derive(Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct Options {
    buttons: Buttons,
}

thread_local! {
    /// What the prelude takes when it begins: the project's own, and those a player left.
    static BEGINS_WITH: RefCell<[Buttons; 2]> = const { RefCell::new([Buttons::new(), Buttons::new()]) };
}

#[derive(Default)]
pub(super) struct Rebound {
    /// Those of the project and the engine.
    own: Buttons,
    /// Those that differ, as they are on the disk.
    kept: Buttons,
    /// What was handed over the last time. Another change is another map.
    known: Option<Handle<Map>>,
}

fn written(actions: &[Action]) -> Buttons {
    let mut all = Buttons::new();
    for action in actions {
        if !action.minus.is_empty() {
            all.insert(format!("-{}", action.name), line(&action.minus));
        }
        all.insert(action.name.clone(), line(&action.plus));
    }
    all
}

/// The buttons in a text such as `Space, Pad.A`, without those that don't exist.
pub(in crate::gameplay) fn read(text: &str) -> impl Iterator<Item = Button> {
    text.split(',').filter_map(|name| Button::parse(name.trim()))
}

impl Rebound {
    /// Takes the actions of a project with what the player made of them the last time. The second value is what is wrong
    /// with that.
    pub fn open(vm: &mut Vm, manifest: &str, is_3d: bool, kept: Option<String>) -> Result<(Self, Option<String>), GameplayError> {
        let mut actions = packages::engine_actions(is_3d);
        for own in packages::actions(manifest) {
            actions.retain(|action| action.name != own.name);
            actions.push(own);
        }
        let own = written(&actions);
        let mut problem = None;
        let mut kept = kept.map_or_else(Options::default, |text| {
            serde_json::from_str(&text).unwrap_or_else(|error| {
                problem = Some(format!("Can't read the key bindings of the player. Using the defaults. {error}"));
                Options::default()
            })
        });
        // The game may have had other actions then.
        kept.buttons.retain(|name, _| own.contains_key(name));
        let mut all = own.clone();
        all.extend(kept.buttons.clone());
        BEGINS_WITH.set([own.clone(), all]);
        install(vm).map_err(|error| GameplayError::Script(format!("input: {error:?}")))?;
        Ok((Self { own, kept: kept.buttons, known: None }, problem))
    }

    /// Whether the project or the engine has an action of this name.
    pub fn knows(&self, action: &str) -> bool {
        self.own.contains_key(action)
    }
}

fn install(vm: &mut Vm) -> Result<(), Error> {
    let bindings = vm.bindings_mut();
    bindings.install_query(NAMES[0], &[("own", "bool")], "dynamic", |heap, args| {
        let own = matches!(args, [Value::Bool(true)]);
        give(heap, BEGINS_WITH.with_borrow(|[project, player]| if own { project } else { player }.clone()))
    })?;
    let params = &[("buttons", "dynamic"), ("action", "text"), ("button", "dynamic"), ("way", "dynamic")];
    bindings.install_query(NAMES[1], params, "dynamic", rebound)?;
    let params = &[("buttons", "dynamic"), ("own", "dynamic"), ("action", "text")];
    bindings.install_query(NAMES[2], params, "dynamic", reset)
}

fn give(heap: &mut Heap, buttons: Buttons) -> Result<Value, Error> {
    let map = heap.alloc_map()?;
    for (name, list) in buttons {
        heap.map_insert(map, &name, Value::Text(list.as_str().into()))?;
    }
    Ok(Value::Map(map))
}

fn take(heap: &Heap, map: Handle<Map>) -> Result<Buttons, Trap> {
    let texts = heap.map(map)?.iter().filter_map(|(name, list)| match list {
        Value::Text(list) => Some((name.as_str().to_owned(), list.as_str().to_owned())),
        _ => None,
    });
    Ok(texts.collect())
}

/// The buttons after an action got another one. It loses those it had on the same device, and whoever else had the button
/// loses that one.
fn rebound(heap: &mut Heap, args: &[Value]) -> Result<Value, Error> {
    let [Value::Map(map), Value::Text(action), button, way] = args else {
        return Err(Error::Failed("input.rebind expects an action and a button".into()));
    };
    // Whoever waited for a button and got none changes nothing.
    if *button == Value::Null {
        return Ok(args[0].clone());
    }
    let mut all = take(heap, *map)?;
    change(&mut all, action.as_str(), button, way).map_err(Error::Failed)?;
    give(heap, all)
}

/// The buttons after an action got those of the project back.
fn reset(heap: &mut Heap, args: &[Value]) -> Result<Value, Error> {
    let [Value::Map(map), Value::Map(own), Value::Text(action)] = args else {
        return Err(Error::Failed("input.reset expects an action".into()));
    };
    let (mut all, own) = (take(heap, *map)?, take(heap, *own)?);
    change_back(&mut all, &own, action.as_str()).map_err(Error::Failed)?;
    give(heap, all)
}

/// Whoever got one of these buttons meanwhile loses it, but two actions that share one in the project do so again.
fn change_back(all: &mut Buttons, own: &Buttons, action: &str) -> Result<(), String> {
    if !own.contains_key(action) {
        return Err(format!("the project has no action {action}"));
    }
    for entry in [action.to_owned(), format!("-{action}")] {
        let Some(list) = own.get(&entry) else { continue };
        let back: Vec<_> = read(list).collect();
        for (name, others) in all.iter_mut() {
            let shared: Vec<_> = own.get(name).into_iter().flat_map(|own| read(own)).collect();
            let kept: Vec<_> = read(others).filter(|button| !back.contains(button) || shared.contains(button)).collect();
            *others = line(&kept);
        }
        all.insert(entry, list.clone());
    }
    Ok(())
}

fn line(buttons: &[Button]) -> String {
    buttons.iter().map(Button::to_string).collect::<Vec<_>>().join(", ")
}

fn change(all: &mut Buttons, action: &str, button: &Value, way: &Value) -> Result<(), String> {
    let Value::Text(name) = button else {
        return Err("a button must be text, for example \"Space\", \"Mouse.Left\" or \"Pad.A\"".into());
    };
    let Some(button) = Button::parse(name.as_str()) else {
        return Err(format!("button \"{}\" not found. Use a name as in project.hor", name.as_str()));
    };
    if WITHOUT.contains(&action) {
        return Err(format!("{action} is bound to mouse movement and has no button"));
    }
    if !all.contains_key(action) {
        return Err(format!("the project has no action {action}"));
    }
    let is_back = matches!(way, Value::Text(way) if way.as_str() == "minus");
    let entry = if is_back { format!("-{action}") } else { action.to_owned() };
    let Some(had) = all.get(&entry) else { return Err(format!("{action} has only one direction")) };
    let had: Vec<_> = read(had).collect();
    if had.first() == Some(&button) {
        return Ok(());
    }
    let is_pad = |button: &Button| matches!(button, Button::Pad(_));
    for list in all.values_mut() {
        let others: Vec<_> = read(list).filter(|other| *other != button).collect();
        *list = line(&others);
    }
    // The new one is the first, which `input.buttons_of` gives first.
    let others: Vec<_> = had.into_iter().filter(|other| is_pad(other) != is_pad(&button)).collect();
    let now = [vec![button], others].concat();
    all.insert(entry, line(&now));
    Ok(())
}

impl GameplayHost {
    /// The buttons of every action, for [`InputBinder::set_buttons`](crate::gameplay::InputBinder::set_buttons), if they
    /// aren't those of the last call. What the player changed is written down with that.
    pub fn take_buttons(&mut self) -> Option<Vec<(String, String)>> {
        let Ok(&Value::Map(now)) = self.vm.global(self.globals.asked.buttons) else { return None };
        if self.rebound.known == Some(now) {
            return None;
        }
        self.rebound.known = Some(now);
        let all = take(self.vm.heap(), now).ok()?;
        let own = &self.rebound.own;
        let changed: Buttons =
            all.iter().filter(|(name, list)| own.get(*name) != Some(*list)).map(|(name, list)| (name.clone(), list.clone())).collect();
        if changed != self.rebound.kept {
            self.rebound.kept.clone_from(&changed);
            if let Ok(text) = serde_json::to_string_pretty(&Options { buttons: changed }) {
                self.saves.keep_beside(FILE, text + "\n");
            }
        }
        Some(all.into_iter().collect())
    }

    /// Whether a script waits for the next button a player presses, for
    /// [`InputBinder::listen`](crate::gameplay::InputBinder::listen).
    pub fn wants_button(&self) -> bool {
        // Whoever asked for it may be gone since, as one that a limit ended. The game gets its keys back then.
        self.vm.global(self.globals.asked.button_wanted).is_ok_and(|wanted| *wanted == Value::Bool(true))
            && self.vm.waits_in("next_button")
    }

    /// Tells whoever waits which button it was. Those who still wait say so again in the tick that comes.
    pub(super) fn tell_button(&mut self, button: Option<&str>) -> Result<(), Trap> {
        let Asked { button_wanted, button_heard, .. } = self.globals.asked;
        if *self.vm.global(button_wanted)? == Value::Bool(true) {
            self.vm.set_global(button_wanted, Value::Bool(false))?;
        }
        let had = *self.vm.global(button_heard)? != Value::Null;
        if had || button.is_some() {
            self.vm.set_global(button_heard, button.map_or(Value::Null, |button| Value::Text(button.into())))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn buttons() -> Buttons {
        let project = "project { actions: { jump: [Space, W, Pad.A], use: [E, Pad.X], go: { minus: [A], plus: [D, Pad.DPadRight] } } }";
        written(&packages::actions(project))
    }

    fn text(text: &str) -> Value {
        Value::Text(text.into())
    }

    #[test]
    fn a_button_belongs_to_the_action_that_got_it_last() {
        let mut all = buttons();
        change(&mut all, "jump", &text("E"), &Value::Null).unwrap();
        assert_eq!((&*all["jump"], &*all["use"]), ("E, Pad.A", "Pad.X"));
        change(&mut all, "use", &text("Pad.A"), &Value::Null).unwrap();
        assert_eq!((&*all["jump"], &*all["use"]), ("E", "Pad.A"));
        change(&mut all, "go", &text("Mouse.Left"), &text("minus")).unwrap();
        assert_eq!((&*all["-go"], &*all["go"]), ("Mouse.Left", "D, Pad.DPadRight"));
        let before = all.clone();
        change(&mut all, "jump", &text("E"), &Value::Null).unwrap();
        assert_eq!(all, before);
    }

    #[test]
    fn an_action_gets_its_own_buttons_back() {
        let own = buttons();
        let mut all = own.clone();
        change(&mut all, "jump", &text("E"), &Value::Null).unwrap();
        change(&mut all, "use", &text("Space"), &Value::Null).unwrap();
        change_back(&mut all, &own, "jump").unwrap();
        assert_eq!((&*all["jump"], &*all["use"]), ("Space, W, Pad.A", "Pad.X"));
        change_back(&mut all, &own, "use").unwrap();
        assert_eq!(all, own);
        change(&mut all, "go", &text("Q"), &text("minus")).unwrap();
        change_back(&mut all, &own, "go").unwrap();
        assert_eq!(all, own);
        assert!(change_back(&mut all, &own, "fly").is_err());
    }

    #[test]
    fn what_can_not_be_is_said() {
        let mut all = buttons();
        let mut say = |action: &str, button: Value, way: Value| change(&mut all, action, &button, &way).unwrap_err();
        assert!(say("jump", text("Spcae"), Value::Null).contains("button \"Spcae\" not found"));
        assert!(say("fly", text("E"), text("plus")).contains("no action fly"));
        assert!(say("jump", text("E"), text("minus")).contains("only one direction"));
        assert!(say("look_x", text("E"), Value::Null).contains("is bound to mouse movement"));
        assert!(say("jump", Value::Int(3), Value::Null).contains("must be text, for example"));
        assert_eq!(all, buttons());
    }
}
