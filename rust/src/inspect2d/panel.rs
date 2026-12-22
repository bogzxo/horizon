//! The inspector: what the selected thing is made of, a row a member, and every row that
//! can be changed is changed right there while the game runs (`InspectorView`).
//!
//! The rows are a `FormPanel` of `horizon_ui`: a number is typed or stepped (and has the
//! range it says it goes between), a yes or no is ticked, a word is typed, one of a few is
//! picked, two to four numbers get a box each. Something with an inside of its own
//! (a nested type, a list) has a tick that opens it into the same thing one level down,
//! and a tick at the top that goes back. The rows are put together when something is
//! selected and the numbers in them are read again a few times a second, so what the game
//! changes by itself is seen changing.
//!
//! Differences from the C# panel: `FormPanel` has no colour picker, so a colour is four
//! numbers from 0 to 1; its numbers are `f32`, so a whole number past 16 777 216 loses its
//! last digits in a box (the bridge keeps them); and a list cannot be edited as a whole,
//! only through its items.

use glam::{Vec2, Vec3, Vec4};
use horizon_core::Color;
use horizon_scene::World;
use horizon_ui::forms::{FormField, FormKind, FormPanel, FormValue};

use crate::inspect2d::descriptor::{MemberInfo, MemberSnapshot, Snapshot};
use crate::inspect2d::inspector::{Description, Inspector, Target};
use crate::inspect2d::value::{Number, Value, ValueKind, is_colour};

/// Seconds between two reads of the numbers shown (`REFRESH`).
pub const REFRESH: f32 = 0.12;

const KEY_BACK: &str = "back";
const KEY_TITLE: &str = "title";
const KEY_TYPE: &str = "type";
const MEMBER: &str = "m:";
const OPEN: &str = "o:";

/// What the bar at the bottom of the inspector says (`SkylineDebugger.Say`).
#[derive(Clone, Debug, PartialEq)]
pub struct Status {
    pub message: String,
    pub error: bool,
}

/// What a row of the form stands for.
#[derive(Clone, Debug)]
struct Row {
    key: String,
    info: MemberInfo,
    colour: bool,
}

/// The state of the inspector, apart from the form it fills.
#[derive(Default)]
pub struct InspectorPanel {
    target: Option<Target>,
    /// The names of what was opened, one after the other, from the target down.
    path: Vec<String>,
    rows: Vec<Row>,
    /// What the rows were made from, to notice that it changed.
    signature: Vec<(String, ValueKind, bool)>,
    shown_len: usize,
    timer: f32,
    dirty: bool,
    status: Option<Status>,
}

impl InspectorPanel {
    pub fn new() -> Self {
        Self {
            dirty: true,
            ..Self::default()
        }
    }

    /// What is shown, the thing selected.
    pub fn target(&self) -> Option<Target> {
        self.target
    }

    /// What has been opened inside of the target.
    pub fn path(&self) -> &[String] {
        &self.path
    }

    /// The last thing the bar said, if anything.
    pub fn status(&self) -> Option<&Status> {
        self.status.as_ref()
    }

    /// Shows something from its top, forgetting whatever was opened up before.
    pub fn show(&mut self, target: Option<Target>) {
        self.target = target;
        self.path.clear();
        self.status = None;
        self.dirty = true;
    }

    /// Opens a member with an inside of its own.
    pub fn open(&mut self, member: &str) {
        self.path.push(member.to_owned());
        self.dirty = true;
    }

    /// Goes back out of what was opened last.
    pub fn back(&mut self) {
        self.path.pop();
        self.dirty = true;
    }

    /// Reads what is shown again at the next update.
    pub fn invalidate(&mut self) {
        self.dirty = true;
    }

    /// Keeps the form in step with the world: puts the rows together when something
    /// changed, and reads the numbers again every [`REFRESH`] seconds.
    pub fn update(
        &mut self,
        form: &mut FormPanel,
        dt: f32,
        world: &World,
        inspector: &Inspector,
        scene_name: &str,
    ) {
        // Something that is gone is not looked at any more, reading a dead entity proves nothing
        if let Some(target) = self.target {
            if !inspector.exists(world, target) {
                self.show(None);
            }
        }
        self.timer -= dt;
        if !self.dirty && self.timer > 0.0 {
            return;
        }
        self.timer = REFRESH;

        let Some(target) = self.target else {
            self.clear(form);
            return;
        };
        let Some(description) = inspector.describe(world, target, scene_name) else {
            self.show(None);
            self.clear(form);
            return;
        };
        match inspector.snapshot(world, target, &self.path) {
            Ok(snapshot) => {
                let signature = signature_of(&snapshot);
                if self.dirty || signature != self.signature || snapshot.len != self.shown_len {
                    self.rebuild(form, &description, &snapshot);
                    self.signature = signature;
                    self.shown_len = snapshot.len;
                } else {
                    self.refresh_values(form, &snapshot);
                }
            }
            Err(problem) => {
                // What was opened is gone (a list got shorter), the way back is the top
                self.path.clear();
                self.status = Some(Status {
                    message: problem,
                    error: true,
                });
                self.dirty = true;
            }
        }
        self.dirty = false;
    }

    fn clear(&mut self, form: &mut FormPanel) {
        if self.rows.is_empty() && !self.signature.is_empty() {
            return;
        }
        self.rows.clear();
        self.signature.clear();
        self.shown_len = 0;
        form.set_fields(vec![
            FormField::new(KEY_TITLE, "Nothing selected", FormKind::Text)
                .read_only(true)
                .help("pick something in the scene tree"),
        ]);
        form.set_values(Default::default());
        self.dirty = false;
    }

    fn rebuild(&mut self, form: &mut FormPanel, description: &Description, snapshot: &Snapshot) {
        self.rows.clear();
        let mut fields = Vec::new();
        let mut values = std::collections::BTreeMap::new();

        if let Some(parent) = self
            .path
            .iter()
            .rev()
            .nth(1)
            .or_else(|| self.path.first().map(|_| &description.name))
        {
            fields.push(
                FormField::new(KEY_BACK, format!("< {parent}"), FormKind::Flag)
                    .group("Target")
                    .help("tick to go back out of what is open"),
            );
            values.insert(KEY_BACK.to_owned(), FormValue::Bool(false));
        }
        let shown = self
            .path
            .last()
            .cloned()
            .unwrap_or_else(|| description.name.clone());
        fields.push(
            FormField::new(KEY_TITLE, "Name", FormKind::Text)
                .group("Target")
                .read_only(true),
        );
        values.insert(KEY_TITLE.to_owned(), FormValue::Text(shown));
        fields.push(
            FormField::new(KEY_TYPE, "Type", FormKind::Text)
                .group("Target")
                .read_only(true),
        );
        values.insert(
            KEY_TYPE.to_owned(),
            FormValue::Text(snapshot.type_name.clone()),
        );

        for member in &snapshot.members {
            let info = &member.info;
            let colour = matches!(info.kind, ValueKind::Color)
                || (matches!(info.kind, ValueKind::Vec3 | ValueKind::Vec4)
                    && is_colour(&info.name, &info.hint));
            let key = format!("{MEMBER}{}", info.name);
            let tip = format!(
                "{} {}{}",
                info.type_name,
                info.name,
                if info.writable { "" } else { ", read only" }
            );
            match &member.value {
                Err(problem) => {
                    fields.push(
                        FormField::new(&key, &info.name, FormKind::Text)
                            .group(&info.declared_by)
                            .read_only(true)
                            .help(tip),
                    );
                    values.insert(key.clone(), FormValue::Text(format!("threw, {problem}")));
                }
                Ok(value) => {
                    let (kind, form_value) = form_of(info, value, colour);
                    let mut field = FormField::new(&key, &info.name, kind)
                        .group(&info.declared_by)
                        .read_only(!info.writable || matches!(info.kind, ValueKind::Inside))
                        .help(tip);
                    if info.hint.has_range() {
                        field = field
                            .range(info.hint.min, info.hint.max)
                            .step(((info.hint.max - info.hint.min) / 100.0).max(f32::EPSILON));
                    } else if let ValueKind::Number(n) = info.kind {
                        field = field.step(if n.is_whole() { 1.0 } else { 0.1 });
                    }
                    fields.push(field);
                    if let Some(v) = form_value {
                        values.insert(key.clone(), v);
                    }
                    if matches!(info.kind, ValueKind::Inside) {
                        let open_key = format!("{OPEN}{}", info.name);
                        fields.push(
                            FormField::new(
                                &open_key,
                                format!("open {}", info.name),
                                FormKind::Flag,
                            )
                            .group(&info.declared_by)
                            .help("tick to open it into its own rows"),
                        );
                        values.insert(open_key, FormValue::Bool(false));
                    }
                }
            }
            self.rows.push(Row {
                key,
                info: info.clone(),
                colour,
            });
        }
        if snapshot.is_list && snapshot.len > snapshot.members.len() {
            fields.push(
                FormField::new("more", "more", FormKind::Text)
                    .group("Target")
                    .read_only(true),
            );
            values.insert(
                "more".to_owned(),
                FormValue::Text(format!(
                    "... and {} more",
                    snapshot.len - snapshot.members.len()
                )),
            );
        } else if snapshot.is_list && snapshot.len == 0 {
            fields.push(
                FormField::new("empty", "empty", FormKind::Text)
                    .group("Target")
                    .read_only(true),
            );
        }
        form.set_fields(fields);
        form.set_values(values);
    }

    fn refresh_values(&self, form: &mut FormPanel, snapshot: &Snapshot) {
        let typing = form.focus_key().map(str::to_owned);
        for (row, member) in self.rows.iter().zip(&snapshot.members) {
            if typing.as_deref() == Some(row.key.as_str()) {
                continue;
            }
            match &member.value {
                Ok(value) => {
                    if let (_, Some(v)) = form_of(&row.info, value, row.colour) {
                        form.set_value(row.key.clone(), v);
                    }
                }
                Err(problem) => form.set_value(
                    row.key.clone(),
                    FormValue::Text(format!("threw, {problem}")),
                ),
            }
        }
    }

    /// What the form says when it reports `Action::Custom("changed:<key>")`: ticks that open
    /// or go back, and a member written to. Returns whether the key was one of the
    /// inspector's.
    pub fn changed(
        &mut self,
        form: &mut FormPanel,
        key: &str,
        world: &mut World,
        inspector: &Inspector,
    ) -> bool {
        if key == KEY_BACK {
            self.back();
            return true;
        }
        if let Some(member) = key.strip_prefix(OPEN) {
            self.open(member);
            return true;
        }
        let Some(row) = self.rows.iter().find(|r| r.key == key).cloned() else {
            return false;
        };
        let Some(target) = self.target else {
            return true;
        };
        let Some(form_value) = form.value(key).cloned() else {
            return true;
        };
        let result = value_of(&row.info, &form_value, row.colour).and_then(|value| {
            let mut path = self.path.clone();
            path.push(row.info.name.clone());
            inspector.write(world, target, &path, value)
        });
        match result {
            Ok(()) => {
                form.clear_error(key);
                // What was written is read back, it may have been kept inside of what the field holds
                self.dirty = true;
            }
            Err(problem) => {
                form.set_error(key, problem.clone());
                self.status = Some(Status {
                    message: format!("{} wouldn't take that, {problem}", row.info.name),
                    error: true,
                });
                self.dirty = true;
            }
        }
        true
    }
}

fn signature_of(snapshot: &Snapshot) -> Vec<(String, ValueKind, bool)> {
    snapshot
        .members
        .iter()
        .map(|m| (m.info.name.clone(), m.info.kind.clone(), m.info.writable))
        .collect()
}

fn components(kind: &ValueKind, colour: bool) -> usize {
    match kind {
        ValueKind::Vec2 => 2,
        ValueKind::Vec3 => 3,
        ValueKind::Vec4 | ValueKind::Color => 4,
        _ => {
            let _ = colour;
            0
        }
    }
}

/// The editor a row gets and what it holds.
fn form_of(info: &MemberInfo, value: &Value, colour: bool) -> (FormKind, Option<FormValue>) {
    match (&info.kind, value) {
        (ValueKind::Bool, Value::Bool(v)) => (FormKind::Flag, Some(FormValue::Bool(*v))),
        (ValueKind::Number(n), Value::Number(v)) => (
            if n.is_whole() {
                FormKind::Whole
            } else {
                FormKind::Number
            },
            Some(FormValue::Number(v.as_f64() as f32)),
        ),
        (ValueKind::Text, Value::Text(v)) => (FormKind::Text, Some(FormValue::Text(v.clone()))),
        (ValueKind::Vec2, Value::Vec2(v)) => (
            FormKind::Vec { components: 2 },
            Some(FormValue::Vec(vec![v.x, v.y])),
        ),
        (ValueKind::Vec3, Value::Vec3(v)) => (
            FormKind::Vec { components: 3 },
            Some(FormValue::Vec(vec![v.x, v.y, v.z])),
        ),
        (ValueKind::Vec4, Value::Vec4(v)) => (
            FormKind::Vec { components: 4 },
            Some(FormValue::Vec(vec![v.x, v.y, v.z, v.w])),
        ),
        (ValueKind::Color, Value::Color(c)) => (
            FormKind::Vec { components: 4 },
            Some(FormValue::Vec(vec![c.r, c.g, c.b, c.a])),
        ),
        (ValueKind::Choice(names), Value::Choice(i)) => (
            FormKind::choice(names.iter().cloned()),
            names.get(*i).cloned().map(FormValue::Text),
        ),
        (ValueKind::Inside, Value::Inside { type_name, count }) => (
            FormKind::Text,
            Some(FormValue::Text(format!("{type_name} ({count})"))),
        ),
        // `None` has nothing to show, the box stays empty
        (kind, Value::Null) => (
            match kind {
                ValueKind::Bool => FormKind::Flag,
                ValueKind::Number(n) if n.is_whole() => FormKind::Whole,
                ValueKind::Number(_) => FormKind::Number,
                ValueKind::Vec2 | ValueKind::Vec3 | ValueKind::Vec4 | ValueKind::Color => {
                    FormKind::Vec {
                        components: components(kind, colour),
                    }
                }
                ValueKind::Choice(names) => FormKind::choice(names.iter().cloned()),
                _ => FormKind::Text,
            },
            None,
        ),
        (_, other) => (
            FormKind::Text,
            Some(FormValue::Text(other.describe(&info.kind))),
        ),
    }
}

/// What the form holds turned back into what the member takes.
fn value_of(info: &MemberInfo, form: &FormValue, colour: bool) -> Result<Value, String> {
    let _ = colour;
    match (&info.kind, form) {
        (ValueKind::Bool, FormValue::Bool(v)) => Ok(Value::Bool(*v)),
        (ValueKind::Number(kind), FormValue::Number(v)) => {
            Ok(Value::Number(kind.convert(f64::from(*v))))
        }
        (ValueKind::Text, FormValue::Text(v)) => Ok(Value::Text(v.clone())),
        (ValueKind::Vec2, FormValue::Vec(v)) if v.len() >= 2 => {
            Ok(Value::Vec2(Vec2::new(v[0], v[1])))
        }
        (ValueKind::Vec3, FormValue::Vec(v)) if v.len() >= 3 => {
            Ok(Value::Vec3(Vec3::new(v[0], v[1], v[2])))
        }
        (ValueKind::Vec4, FormValue::Vec(v)) if v.len() >= 4 => {
            Ok(Value::Vec4(Vec4::new(v[0], v[1], v[2], v[3])))
        }
        (ValueKind::Color, FormValue::Vec(v)) if v.len() >= 4 => Ok(Value::Color(Color {
            r: v[0],
            g: v[1],
            b: v[2],
            a: v[3],
        })),
        (ValueKind::Choice(names), FormValue::Text(v)) => names
            .iter()
            .position(|n| n == v)
            .map(Value::Choice)
            .ok_or_else(|| format!("'{v}' is not one of {}", names.join(", "))),
        _ => Err(format!("{} cannot take that", info.type_name)),
    }
}

/// The numbers of a snapshot as the bridge sends them, for tests and for the agent.
pub fn number_of(snapshot: &MemberSnapshot) -> Option<Number> {
    match &snapshot.value {
        Ok(Value::Number(n)) => Some(*n),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inspect2d::descriptor::InspectType;
    use crate::inspect2d::value::NumberKind;
    use horizon_scene::Component;

    struct Walker {
        speed: f32,
        label: String,
    }
    impl Component for Walker {}

    fn inspector() -> Inspector {
        let mut inspector = Inspector::new();
        inspector.register(
            InspectType::new("Walker")
                .field("speed", |w: &Walker| w.speed, |w, v| w.speed = v)
                .range(0.0, 400.0)
                .field("label", |w: &Walker| w.label.clone(), |w, v| w.label = v),
        );
        inspector
    }

    #[test]
    fn a_change_in_the_form_is_written_to_the_component() {
        let mut world = World::new();
        let e = world.spawn("Hero");
        let id = world
            .add(
                e,
                Walker {
                    speed: 120.0,
                    label: String::new(),
                },
            )
            .unwrap();
        let inspector = inspector();
        let mut panel = InspectorPanel::new();
        let mut form = FormPanel::new();
        panel.show(Some(Target::Component(id)));
        panel.update(&mut form, 0.0, &world, &inspector, "");
        assert_eq!(form.value("m:speed"), Some(&FormValue::Number(120.0)));

        form.set_value("m:speed", FormValue::Number(200.0));
        assert!(panel.changed(&mut form, "m:speed", &mut world, &inspector));
        assert_eq!(world.component::<Walker>(id).unwrap().speed, 200.0);
    }

    #[test]
    fn an_entity_shows_its_pose_and_opens_it() {
        let mut world = World::new();
        let e = world.spawn("Hero");
        let inspector = inspector();
        let mut panel = InspectorPanel::new();
        let mut form = FormPanel::new();
        panel.show(Some(Target::Entity(e)));
        panel.update(&mut form, 0.0, &world, &inspector, "");
        assert!(form.fields().iter().any(|f| f.key == "o:Transform"));

        form.set_value("o:Transform", FormValue::Bool(true));
        panel.changed(&mut form, "o:Transform", &mut world, &inspector);
        panel.update(&mut form, 0.0, &world, &inspector, "");
        assert!(form.fields().iter().any(|f| f.key == "m:Position"));
        form.set_value("m:Position", FormValue::Vec(vec![3.0, 4.0]));
        panel.changed(&mut form, "m:Position", &mut world, &inspector);
        assert_eq!(
            world.entity(e).unwrap().transform().position,
            Vec2::new(3.0, 4.0)
        );
        assert!(form.fields().iter().any(|f| f.key == "back"));
        let _ = NumberKind::F32;
    }

    #[test]
    fn what_is_gone_is_not_shown_any_more() {
        let mut world = World::new();
        let e = world.spawn("Hero");
        let inspector = Inspector::new();
        let mut panel = InspectorPanel::new();
        let mut form = FormPanel::new();
        panel.show(Some(Target::Entity(e)));
        panel.update(&mut form, 0.0, &world, &inspector, "");
        world.destroy(e);
        panel.update(&mut form, 1.0, &world, &inspector, "");
        assert_eq!(panel.target(), None);
    }
}
