//! Fields that move to another value by themselves, which scripts ask for with `tween`. Each fixed tick moves them once,
//! before the scripts run. The list belongs to the state of a game, so going back leads into the middle of one. Each has a
//! task, which a script can wait for, pause or stop. It gives `true` when the field got there, and `false` when another tween
//! took it over or its entity is gone.
use std::{collections::HashMap, ops::ControlFlow};

use glam::{Quat, Vec4};
use hidl_runtime::{Handle, Heap, Object, PortableValue, TaskId, Text, Trap, Value};
use horizon_tween::Easing;

use super::{
    super::{convert::{as_f64, color_of}, plane2d::seconds, view3d::read_vec3},
    changes::{Changed, hook_of},
    CompType, GameplayHost, Rc, read_vec2,
};
use crate::{
    assets2d::PropertyKind,
    scene::{EntityId, World},
};

/// By the names that scripts use.
const EASINGS: [(&str, Easing); 31] = [
    ("linear", Easing::Linear),
    ("in_sine", Easing::InSine),
    ("out_sine", Easing::OutSine),
    ("in_out_sine", Easing::InOutSine),
    ("in_quad", Easing::InQuad),
    ("out_quad", Easing::OutQuad),
    ("in_out_quad", Easing::InOutQuad),
    ("in_cubic", Easing::InCubic),
    ("out_cubic", Easing::OutCubic),
    ("in_out_cubic", Easing::InOutCubic),
    ("in_quart", Easing::InQuart),
    ("out_quart", Easing::OutQuart),
    ("in_out_quart", Easing::InOutQuart),
    ("in_quint", Easing::InQuint),
    ("out_quint", Easing::OutQuint),
    ("in_out_quint", Easing::InOutQuint),
    ("in_expo", Easing::InExpo),
    ("out_expo", Easing::OutExpo),
    ("in_out_expo", Easing::InOutExpo),
    ("in_circ", Easing::InCirc),
    ("out_circ", Easing::OutCirc),
    ("in_out_circ", Easing::InOutCirc),
    ("in_back", Easing::InBack),
    ("out_back", Easing::OutBack),
    ("in_out_back", Easing::InOutBack),
    ("in_elastic", Easing::InElastic),
    ("out_elastic", Easing::OutElastic),
    ("in_out_elastic", Easing::InOutElastic),
    ("in_bounce", Easing::InBounce),
    ("out_bounce", Easing::OutBounce),
    ("in_out_bounce", Easing::InOutBounce),
];

/// The curve that a script names, and an even way without a name.
pub(super) fn easing_of(ease: &Value) -> Result<Easing, String> {
    match ease {
        Value::Null => Ok(Easing::Linear),
        Value::Text(ease) => {
            let known = EASINGS.iter().find(|(name, _)| *name == ease.as_str());
            known.map(|(_, easing)| *easing).ok_or_else(|| format!("easing curve `{}` not found", ease.as_str()))
        }
        _ => Err("`ease` must be the name of an easing curve".into()),
    }
}

/// What kind of value a field holds. It keeps it on the way.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Form {
    Int,
    /// A color as `0xrrggbb`.
    Hex,
    F32,
    F64,
    Px,
    Pt,
    Em,
    Percent,
    Degrees,
    Milliseconds,
    Seconds,
    Vec2,
    Vec3,
    Vec4,
    Quat,
}

type Lanes = [f64; 4];

fn single(n: f64) -> Lanes {
    [n, 0.0, 0.0, 0.0]
}

fn wide(lanes: [f32; 4]) -> Lanes {
    lanes.map(f64::from)
}

fn color(hex: i64) -> Lanes {
    let color = color_of(hex);
    wide([color.r, color.g, color.b, color.a])
}

impl Form {
    /// Of the value that a field has now.
    fn of(value: &Value, is_color: bool) -> Option<(Self, Lanes)> {
        Some(match value {
            Value::Int(hex) if is_color => (Self::Hex, color(*hex)),
            Value::Int(n) => (Self::Int, single(*n as f64)),
            Value::F32(n) => (Self::F32, single(f64::from(*n))),
            Value::F64(n) => (Self::F64, single(*n)),
            Value::Px(n) => (Self::Px, single(*n)),
            Value::Pt(n) => (Self::Pt, single(*n)),
            Value::Em(n) => (Self::Em, single(*n)),
            Value::Percent(n) => (Self::Percent, single(*n)),
            Value::Degrees(n) => (Self::Degrees, single(*n)),
            Value::Milliseconds(n) => (Self::Milliseconds, single(*n)),
            Value::Seconds(n) => (Self::Seconds, single(*n)),
            Value::Vec2([x, y]) => (Self::Vec2, wide([*x, *y, 0.0, 0.0])),
            Value::Vec3([x, y, z]) => (Self::Vec3, wide([*x, *y, *z, 0.0])),
            Value::Vec4(v) => (Self::Vec4, wide(**v)),
            Value::Quat(v) => (Self::Quat, wide(**v)),
            _ => return None,
        })
    }

    /// The value that a script wants the field to have, if it can have it.
    fn read(self, heap: &Heap, value: &Value) -> Option<Lanes> {
        let lanes = match (self, value) {
            (Self::Hex | Self::Vec3 | Self::Vec4, Value::Int(hex)) => color(*hex),
            (Self::Hex | Self::Vec4, Value::Vec3([r, g, b])) => wide([*r, *g, *b, 1.0]),
            (Self::Hex | Self::Vec4, Value::Vec4(v)) | (Self::Quat, Value::Quat(v)) => wide(**v),
            (Self::Vec2, value) => read_vec2(heap, value).map(|v| wide([v.x, v.y, 0.0, 0.0]))?,
            (Self::Vec3, value) => read_vec3(heap, value).map(|v| wide([v.x, v.y, v.z, 0.0]))?,
            (Self::Milliseconds, value) => single(f64::from(seconds(value)?) * 1000.0),
            (Self::Seconds, value) => single(f64::from(seconds(value)?)),
            (Self::Hex | Self::Vec4 | Self::Quat, _) => return None,
            (_, value) => match Self::of(value, false)? {
                (Self::Vec2 | Self::Vec3 | Self::Vec4 | Self::Quat, _) => return None,
                (form, lanes) if form == self || as_f64(value).is_some() => lanes,
                _ => return None,
            },
        };
        lanes.iter().all(|n| n.is_finite()).then_some(lanes)
    }

    fn write(self, lanes: Lanes) -> Value {
        let [x, y, z, w] = lanes.map(|n| n as f32);
        let n = lanes[0];
        match self {
            Self::Int => Value::Int(n.round_ties_even() as i64),
            Self::Hex => {
                let byte = |n: f64| (n.clamp(0.0, 1.0) * 255.0).round() as i64;
                Value::Int(byte(lanes[0]) << 16 | byte(lanes[1]) << 8 | byte(lanes[2]))
            }
            Self::F32 => Value::F32(x),
            Self::F64 => Value::F64(n),
            Self::Px => Value::Px(n),
            Self::Pt => Value::Pt(n),
            Self::Em => Value::Em(n),
            Self::Percent => Value::Percent(n),
            Self::Degrees => Value::Degrees(n),
            Self::Milliseconds => Value::Milliseconds(n),
            Self::Seconds => Value::Seconds(n),
            Self::Vec2 => Value::Vec2([x, y]),
            Self::Vec3 => Value::Vec3([x, y, z]),
            Self::Vec4 => Value::Vec4([x, y, z, w].into()),
            Self::Quat => Value::Quat([x, y, z, w].into()),
        }
    }

    fn between(self, from: Lanes, to: Lanes, share: f32) -> Lanes {
        if self == Self::Quat {
            let turn = |lanes: Lanes| Quat::from_vec4(Vec4::from_array(lanes.map(|n| n as f32))).normalize();
            return wide(turn(from).slerp(turn(to), share).to_array());
        }
        let share = f64::from(share);
        std::array::from_fn(|lane| from[lane] + (to[lane] - from[lane]) * share)
    }
}

/// One field on its way.
#[derive(Clone)]
pub(super) struct Tween {
    /// Kept alive by the list in the prelude.
    target: Handle<Object>,
    /// Whose field it is, unless it belongs to an object of the scripts alone.
    entity: Option<EntityId>,
    /// Whether the engine has the field too, see [`Place::is_shown`].
    is_shown: bool,
    pub(super) task: TaskId,
    field: Text,
    /// Where its object keeps the hook for it, if there is one.
    hook: Text,
    form: Form,
    from: Lanes,
    to: Lanes,
    easing: Easing,
    age: f64,
    /// In seconds.
    length: f64,
}

/// What a script asked for.
struct Request {
    target: Handle<Object>,
    field: Text,
    to: Value,
    time: Value,
    ease: Value,
    task: TaskId,
}

/// Whose object a target is, and which of the fields of a component are colors, whose numbers aren't ones to count with.
#[derive(Clone, Default)]
struct Place {
    entity: Option<EntityId>,
    /// Whether it shows an entity, its pose or a component. The engine writes there too, and in its own way. A color that
    /// a script gave as `0xff4040` is four numbers after that, so another kind of value doesn't mean another field.
    is_shown: bool,
    component: Option<Rc<CompType>>,
}

/// Less than this is a matter of rounding, so that a tween ends in the tick in which waiting for its time does.
pub(super) const NEARLY: f64 = 1e-4;

impl Tween {
    /// Moves it on by so many seconds. It breaks off with whether it is there. A field with a hook for it is among `changed`
    /// then, with the value it had.
    fn go_on(&mut self, heap: &mut Heap, seconds: f64, changed: &mut Vec<Changed>) -> Result<ControlFlow<bool>, Trap> {
        let mut before = None;
        if !self.is_shown {
            // A script that was saved may have another kind of value there now, or no such field.
            let fields = heap.object(self.target)?;
            let now = fields.get(self.field.as_str());
            before = now.filter(|_| fields.get(self.hook.as_str()).is_some()).cloned();
            if now.and_then(|now| Form::of(now, false)).is_none_or(|(form, _)| form != self.form) {
                return Ok(ControlFlow::Break(false));
            }
        }
        self.age += seconds;
        let is_there = self.age + NEARLY >= self.length;
        let lanes = if is_there {
            self.to
        } else {
            self.form.between(self.from, self.to, self.easing.apply((self.age / self.length) as f32))
        };
        heap.set_field(self.target, self.field.as_str(), self.form.write(lanes))?;
        changed.extend(before.map(|before| (self.target, self.field.clone(), before)));
        Ok(if is_there { ControlFlow::Break(true) } else { ControlFlow::Continue(()) })
    }
}

impl GameplayHost {
    /// Begins the tweens the scripts asked for since the last tick and moves all of them on.
    pub(super) fn run_tweens(&mut self, world: &World, dt: f32) -> Result<(), Trap> {
        self.begin_tweens()?;
        if self.state.tweens.is_empty() {
            return Ok(());
        }
        let before = self.state.tweens.len();
        let (mut fault, mut changed) = (None, vec![]);
        let vm = &mut self.vm;
        self.state.tweens.retain_mut(|tween| {
            // A script may have stopped it, also as the loser of a `race`.
            if vm.task_is_done(tween.task) {
                return false;
            }
            // Or paused it, or what it belongs to.
            if vm.stands_still(tween.task) && tween.entity.is_none_or(|entity| world.contains(entity)) {
                return true;
            }
            let mut got_there = false;
            if tween.entity.is_none_or(|entity| world.contains(entity)) {
                match tween.go_on(vm.heap_mut(), f64::from(dt), &mut changed) {
                    Ok(ControlFlow::Continue(())) => return true,
                    Ok(ControlFlow::Break(there)) => got_there = there,
                    Err(trap) => fault = Some(trap),
                }
            }
            vm.end_task(tween.task, PortableValue::Bool(got_there));
            false
        });
        if self.state.tweens.len() != before {
            self.keep_targets()?;
        }
        self.note_changes(changed)?;
        fault.map_or(Ok(()), Err)
    }

    fn keep_targets(&mut self) -> Result<(), Trap> {
        let tweens = &self.state.tweens;
        let targets: Vec<_> = tweens.iter().map(|tween| Value::Object(tween.target)).collect();
        let kept = if targets.is_empty() { Value::Null } else { Value::List(self.vm.heap_mut().list_from(targets)?) };
        self.vm.set_global(self.globals.asked.tweens_running, kept)
    }

    /// Begins what the scripts asked for. It has to come before tasks are delivered, as theirs would end then.
    pub(super) fn begin_tweens(&mut self) -> Result<(), Trap> {
        let wanted = self.globals.asked.tweens;
        let mut next = match self.vm.global(wanted)? {
            Value::Null => return Ok(()),
            next => next.clone(),
        };
        self.vm.set_global(wanted, Value::Null)?;
        let mut asked = Vec::new();
        while let Value::Object(request) = next {
            let fields = self.vm.heap().object(request)?;
            let get = |name: &str| fields.get(name).cloned().unwrap_or(Value::Null);
            next = get("before");
            let Value::Task(task) = get("task") else { continue };
            let task = self.vm.heap().task(task)?.id;
            let (Value::Object(target), Value::Text(field)) = (get("target"), get("field")) else { continue };
            asked.push(Request { target, field, to: get("to"), time: get("time"), ease: get("ease"), task });
        }
        let places = self.places_of(&asked);
        for request in asked.into_iter().rev() {
            // One that was stopped in the tick in which it was asked for never begins.
            if !self.vm.hold_task(request.task) {
                continue;
            }
            let place = places.get(&request.target.to_bits()).cloned().unwrap_or_default();
            let (field, task) = (request.field.clone(), request.task);
            if let Err(problem) = self.begin_tween(request, &place) {
                self.vm.end_task(task, PortableValue::Bool(false));
                self.say(format!("tween of `{}`: {problem}", field.as_str()));
            }
        }
        self.keep_targets()
    }

    fn begin_tween(&mut self, request: Request, place: &Place) -> Result<(), String> {
        let Request { target, field, to, time, ease, task } = request;
        let name = field.as_str();
        let is_color = place.component.as_ref().is_some_and(|ty| ty.kind_of(name) == Some(PropertyKind::Color));
        let heap = self.vm.heap();
        let fields = heap.object(target).map_err(|trap| trap.to_string())?;
        let now = fields.get(name).ok_or("field not found")?;
        // The checker says so too, unless it was reached through a `dynamic`.
        if fields.shape().is_some() {
            return Err(Trap::ReadOnlyRecord.to_string());
        }
        if let Some(reason) = self.vm.read_only(target, name) {
            return Err(reason.to_string());
        }
        let (form, from) = Form::of(now, is_color).ok_or("the value can't be interpolated")?;
        let to = form.read(heap, &to).ok_or("the value can't be changed to the type of `to`")?;
        let length = f64::from(seconds(&time).ok_or("`time` must be a duration such as `0.5s`")?);
        let easing = easing_of(&ease)?;
        // The later one goes on from where the field is, and who waited for the other one goes on too.
        let vm = &mut self.vm;
        self.state.tweens.retain(|tween| {
            let is_other = tween.target != target || tween.field.as_str() != name;
            if !is_other {
                vm.end_task(tween.task, PortableValue::Bool(false));
            }
            is_other
        });
        let Place { entity, is_shown, .. } = *place;
        let hook = hook_of(name);
        self.state.tweens.push(Tween { target, entity, is_shown, task, field, hook, form, from, to, easing, age: 0.0, length });
        Ok(())
    }

    /// Where the targets are, by [`Handle::to_bits`]. One walk finds them all.
    fn places_of(&self, asked: &[Request]) -> HashMap<(u64, u32), Place> {
        let mut places: HashMap<_, _> = asked.iter().map(|one| (one.target.to_bits(), Place::default())).collect();
        for (id, view) in self.state.views.0.iter().flatten() {
            let of_entity = Place { entity: Some(*id), is_shown: true, component: None };
            for object in view.objects().into_iter().flatten() {
                if let Some(place) = places.get_mut(&object.to_bits()) {
                    *place = of_entity.clone();
                }
            }
            for comp in &view.comps {
                if let Some(place) = places.get_mut(&comp.handle.to_bits()) {
                    *place = Place { component: Some(comp.ty.clone()), ..of_entity };
                }
            }
        }
        for instance in &self.state.instances {
            if let Value::Object(object) = instance.object
                && let Some(place) = places.get_mut(&object.to_bits())
            {
                place.entity = Some(instance.entity);
            }
        }
        places
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_field_keeps_its_kind_of_value_on_the_way() {
        let heap = Heap::with_limit(1 << 20).unwrap();
        let half = |now: Value, to: Value, is_color: bool| {
            let (form, from) = Form::of(&now, is_color).unwrap();
            form.read(&heap, &to).map(|to| form.write(form.between(from, to, 0.5)))
        };
        assert_eq!(half(Value::F32(1.0), Value::Int(4), false), Some(Value::F32(2.5)));
        assert_eq!(half(Value::Int(0), Value::F64(5.0), false), Some(Value::Int(2)));
        assert_eq!(half(Value::Degrees(10.0), Value::Degrees(30.0), false), Some(Value::Degrees(20.0)));
        assert_eq!(half(Value::Seconds(1.0), Value::Milliseconds(2000.0), false), Some(Value::Seconds(1.5)));
        assert_eq!(half(Value::Vec2([0.0, 2.0]), Value::Vec2([4.0, 2.0]), false), Some(Value::Vec2([2.0, 2.0])));
        assert_eq!(half(Value::Int(0xff0000), Value::Int(0x0000ff), true), Some(Value::Int(0x800080)));
        assert_eq!(half(Value::F32(1.0), Value::Vec2([1.0, 1.0]), false), None);
        assert_eq!(half(Value::F32(1.0), Value::Null, false), None);
        assert!(Form::of(&Value::Bool(true), false).is_none());
        let quarter = Quat::from_rotation_z(std::f32::consts::FRAC_PI_2);
        let turned = half(Value::Quat([0.0, 0.0, 0.0, 1.0].into()), Value::Quat(quarter.to_array().into()), false);
        let Some(Value::Quat(turned)) = turned else { panic!("{turned:?}") };
        let eighth = Quat::from_rotation_z(std::f32::consts::FRAC_PI_4);
        assert!(Quat::from_array(*turned).abs_diff_eq(eighth, 1e-5));
    }
}
