//! What there is to show of a type, declared once and kept (`Inspectable.MembersOf`).
//!
//! C# finds the fields and properties of an object by reflection. Here a type declares
//! them: every member is a name, a way to read it and, where it can be changed, a way to
//! write it. A member that is not declared is not shown, which is what
//! `[HideInInspector]` does, and one that is declared is shown whether it is public or
//! not, which is what `[Inspect]` does for a private field. The description is plain
//! data built by calling the methods below, so it needs no macros and no `unsafe`.

use std::sync::Arc;

use crate::inspect2d::value::{Hint, InspectValue, Value, ValueKind, short_type_name};

/// Most items of a list that get a row, the rest are said to be there (`MOST_ITEMS`).
pub const MOST_ITEMS: usize = 64;

/// What one row of the inspector says about a member.
#[derive(Clone, Debug, PartialEq)]
pub struct MemberInfo {
    pub name: String,
    pub kind: ValueKind,
    /// What the member's type is called.
    pub type_name: String,
    /// What it comes from, a group of rows is made for each (`InspectedMember.DeclaredBy`).
    pub declared_by: String,
    pub writable: bool,
    pub hint: Hint,
    /// Whether `None` is a value it can have.
    pub nullable: bool,
}

/// A member and what it holds at this moment.
#[derive(Clone, Debug, PartialEq)]
pub struct MemberSnapshot {
    pub info: MemberInfo,
    /// What was read, or what went wrong reading it (a getter that does something can fail).
    pub value: Result<Value, String>,
}

/// What an object, or one level of what is inside of it, holds at this moment.
#[derive(Clone, Debug, PartialEq)]
pub struct Snapshot {
    pub type_name: String,
    pub members: Vec<MemberSnapshot>,
    /// A list of things, each a member named `[0]`, `[1]` and so on, rather than an object.
    pub is_list: bool,
    /// How many things there are in a list, which can be more than get a row.
    pub len: usize,
}

type Read<T> = Box<dyn Fn(&T) -> Result<Value, String> + Send + Sync>;
type Write<T> = Box<dyn Fn(&mut T, &[String], Value) -> Result<(), String> + Send + Sync>;
type Open<T> = Box<dyn Fn(&T, &[String]) -> Result<Snapshot, String> + Send + Sync>;

struct Member<T> {
    info: MemberInfo,
    read: Read<T>,
    write: Option<Write<T>>,
    /// For a member with an inside, the way to look into it.
    open: Option<Open<T>>,
}

/// The members of a type `T`.
pub struct InspectType<T> {
    name: String,
    members: Vec<Member<T>>,
    group: String,
}

impl<T: 'static> InspectType<T> {
    /// A description of a type called `name`, with nothing declared yet. Members declared
    /// from here on belong to a group of the same name until [`group`](Self::group) says otherwise.
    pub fn new(name: impl Into<String>) -> Self {
        let name = name.into();
        Self {
            group: name.clone(),
            name,
            members: Vec::new(),
        }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// Starts a group of rows, named by what they come from. Rust has no base classes, so
    /// what C# calls what a type "got from what it is derived from" is declared as a group
    /// of its own, the type's own members first.
    #[must_use]
    pub fn group(mut self, declared_by: impl Into<String>) -> Self {
        self.group = declared_by.into();
        self
    }

    /// Wraps the type in an `Arc`, the form [`nested`](Self::nested) takes.
    pub fn shared(self) -> Arc<Self> {
        Arc::new(self)
    }

    fn push(
        &mut self,
        info: MemberInfo,
        read: Read<T>,
        write: Option<Write<T>>,
        open: Option<Open<T>>,
    ) {
        self.members.push(Member {
            info,
            read,
            write,
            open,
        });
    }

    fn info<V: InspectValue>(&self, name: &str, writable: bool) -> MemberInfo {
        MemberInfo {
            name: name.to_owned(),
            kind: V::kind(),
            type_name: short_type_name(&V::type_name()),
            declared_by: self.group.clone(),
            writable,
            hint: Hint::default(),
            nullable: false,
        }
    }

    /// A member that is read and written.
    #[must_use]
    pub fn field<V, G, S>(mut self, name: &str, get: G, set: S) -> Self
    where
        V: InspectValue + 'static,
        G: Fn(&T) -> V + Send + Sync + 'static,
        S: Fn(&mut T, V) + Send + Sync + 'static,
    {
        let info = self.info::<V>(name, true);
        let label = name.to_owned();
        self.push(
            info,
            Box::new(move |t| Ok(get(t).to_value())),
            Some(Box::new(move |t, rest, value| {
                if !rest.is_empty() {
                    return Err(format!("{label} has no members"));
                }
                set(t, V::from_value(&value)?);
                Ok(())
            })),
            None,
        );
        self
    }

    /// A member that is read only, one with no setter or one whose setter is for whoever
    /// makes the thing.
    #[must_use]
    pub fn read_only<V, G>(mut self, name: &str, get: G) -> Self
    where
        V: InspectValue + 'static,
        G: Fn(&T) -> V + Send + Sync + 'static,
    {
        let info = self.info::<V>(name, false);
        self.push(info, Box::new(move |t| Ok(get(t).to_value())), None, None);
        self
    }

    /// A member whose reading can fail, which is shown as having thrown rather than hidden.
    #[must_use]
    pub fn try_read_only<V, G>(mut self, name: &str, get: G) -> Self
    where
        V: InspectValue + 'static,
        G: Fn(&T) -> Result<V, String> + Send + Sync + 'static,
    {
        let info = self.info::<V>(name, false);
        self.push(
            info,
            Box::new(move |t| get(t).map(|v| v.to_value())),
            None,
            None,
        );
        self
    }

    /// One of a few, shown as a list to pick from. `get` and `set` use the position in
    /// `variants`.
    #[must_use]
    pub fn choice<G, S>(mut self, name: &str, variants: &[&str], get: G, set: Option<S>) -> Self
    where
        G: Fn(&T) -> usize + Send + Sync + 'static,
        S: Fn(&mut T, usize) + Send + Sync + 'static,
    {
        let names: Vec<String> = variants.iter().map(|v| (*v).to_owned()).collect();
        let count = names.len();
        let info = MemberInfo {
            name: name.to_owned(),
            kind: ValueKind::Choice(names),
            type_name: short_type_name(&self.name),
            declared_by: self.group.clone(),
            writable: set.is_some(),
            hint: Hint::default(),
            nullable: false,
        };
        let label = name.to_owned();
        self.push(
            info,
            Box::new(move |t| Ok(Value::Choice(get(t)))),
            set.map(|set| -> Write<T> {
                Box::new(move |t, rest, value| {
                    if !rest.is_empty() {
                        return Err(format!("{label} has no members"));
                    }
                    match value {
                        Value::Choice(i) if i < count => {
                            set(t, i);
                            Ok(())
                        }
                        other => Err(format!("{label} can't be set to {other:?}")),
                    }
                })
            }),
            None,
        );
        self
    }

    /// A member with an inside of its own, which opens up into the same thing one level
    /// down. Because a path into it is followed with real borrows, it is changed where it
    /// is and nothing has to be put back (the "struct in its box" of the C# inspector).
    #[must_use]
    pub fn nested<N, G, M>(self, name: &str, ty: Arc<InspectType<N>>, get: G, get_mut: M) -> Self
    where
        N: 'static,
        G: Fn(&T) -> &N + Send + Sync + 'static,
        M: Fn(&mut T) -> &mut N + Send + Sync + 'static,
    {
        self.nested_inner(name, ty, get, Some(get_mut))
    }

    /// Like [`nested`](Self::nested), for what can be looked into but not changed.
    #[must_use]
    pub fn nested_read_only<N, G>(self, name: &str, ty: Arc<InspectType<N>>, get: G) -> Self
    where
        N: 'static,
        G: Fn(&T) -> &N + Send + Sync + 'static,
    {
        self.nested_inner::<N, G, fn(&mut T) -> &mut N>(name, ty, get, None)
    }

    #[must_use]
    fn nested_inner<N, G, M>(
        mut self,
        name: &str,
        ty: Arc<InspectType<N>>,
        get: G,
        get_mut: Option<M>,
    ) -> Self
    where
        N: 'static,
        G: Fn(&T) -> &N + Send + Sync + 'static,
        M: Fn(&mut T) -> &mut N + Send + Sync + 'static,
    {
        let info = MemberInfo {
            name: name.to_owned(),
            kind: ValueKind::Inside,
            type_name: short_type_name(&ty.name),
            declared_by: self.group.clone(),
            writable: false,
            hint: Hint::default(),
            nullable: false,
        };
        let read_ty = Arc::clone(&ty);
        let open_ty = Arc::clone(&ty);
        self.push(
            info,
            Box::new(move |_| {
                Ok(Value::Inside {
                    type_name: short_type_name(&read_ty.name),
                    count: read_ty.members.len(),
                })
            }),
            get_mut.map(|get_mut| -> Write<T> {
                let ty = Arc::clone(&ty);
                Box::new(move |t, rest, value| ty.write(get_mut(t), rest, value))
            }),
            Some(Box::new(move |t, rest| open_ty.snapshot_at(get(t), rest))),
        );
        self
    }

    /// A list of things of one type, each opening up like [`nested`](Self::nested). The
    /// things are named `[0]`, `[1]` and so on in a path.
    #[must_use]
    pub fn nested_list<N, G, M>(
        self,
        name: &str,
        ty: Arc<InspectType<N>>,
        get: G,
        get_mut: M,
    ) -> Self
    where
        N: 'static,
        G: Fn(&T) -> &[N] + Send + Sync + 'static,
        M: Fn(&mut T) -> &mut [N] + Send + Sync + 'static,
    {
        self.nested_list_inner(name, ty, get, Some(get_mut))
    }

    /// Like [`nested_list`](Self::nested_list), for a list that can be looked into but not changed.
    #[must_use]
    pub fn nested_list_read_only<N, G>(self, name: &str, ty: Arc<InspectType<N>>, get: G) -> Self
    where
        N: 'static,
        G: Fn(&T) -> &[N] + Send + Sync + 'static,
    {
        self.nested_list_inner::<N, G, fn(&mut T) -> &mut [N]>(name, ty, get, None)
    }

    #[must_use]
    fn nested_list_inner<N, G, M>(
        mut self,
        name: &str,
        ty: Arc<InspectType<N>>,
        get: G,
        get_mut: Option<M>,
    ) -> Self
    where
        N: 'static,
        G: Fn(&T) -> &[N] + Send + Sync + 'static,
        M: Fn(&mut T) -> &mut [N] + Send + Sync + 'static,
    {
        let get = Arc::new(get);
        let list_name = format!("Vec<{}>", short_type_name(&ty.name));
        let info = MemberInfo {
            name: name.to_owned(),
            kind: ValueKind::Inside,
            type_name: list_name.clone(),
            declared_by: self.group.clone(),
            writable: false,
            hint: Hint::default(),
            nullable: false,
        };
        let read_get = Arc::clone(&get);
        let read_name = list_name.clone();
        let open_ty = Arc::clone(&ty);
        self.push(
            info,
            Box::new(move |t| {
                Ok(Value::Inside {
                    type_name: read_name.clone(),
                    count: (*read_get)(t).len(),
                })
            }),
            get_mut.map(|get_mut| -> Write<T> {
                let ty = Arc::clone(&ty);
                Box::new(move |t, rest, value| {
                    let Some((first, rest)) = rest.split_first() else {
                        return Err("a list can only be changed by its items".to_owned());
                    };
                    let index = parse_index(first)?;
                    let items = get_mut(t);
                    let len = items.len();
                    let item = items.get_mut(index).ok_or_else(|| {
                        format!("Index {index} is out of range. Number of items: {len}.")
                    })?;
                    ty.write(item, rest, value)
                })
            }),
            Some(Box::new(move |t, rest| {
                let items = (*get)(t);
                match rest.split_first() {
                    None => Ok(list_snapshot(&open_ty, &list_name, items)),
                    Some((first, rest)) => {
                        let index = parse_index(first)?;
                        let item = items.get(index).ok_or_else(|| {
                            format!(
                                "Index {index} is out of range. Number of items: {}.",
                                items.len()
                            )
                        })?;
                        open_ty.snapshot_at(item, rest)
                    }
                }
            })),
        );
        self
    }

    fn last(&mut self) -> &mut MemberInfo {
        &mut self
            .members
            .last_mut()
            .expect("declare a member first")
            .info
    }

    /// The least and the most the last member can be dragged to, a slider is shown between
    /// the two (`[Inspect(min, max)]`).
    #[must_use]
    pub fn range(mut self, min: f32, max: f32) -> Self {
        let hint = &mut self.last().hint;
        hint.min = min;
        hint.max = max;
        self
    }

    /// Says the last member is a colour, for one not called a colour or a tint
    /// (`[Inspect(Color = true)]`).
    #[must_use]
    pub fn colour(mut self) -> Self {
        self.last().hint.colour = true;
        self
    }

    /// What the last member is called in the inspector (`[Inspect(Name = ...)]`).
    #[must_use]
    pub fn named(mut self, display: &str) -> Self {
        self.last().name = display.to_owned();
        self
    }

    /// Marks the last member as one that can be `None`.
    #[must_use]
    pub fn nullable(mut self) -> Self {
        self.last().nullable = true;
        self
    }

    /// The names of the members, in the order they are shown.
    pub fn member_names(&self) -> impl Iterator<Item = &str> {
        self.members.iter().map(|m| m.info.name.as_str())
    }

    pub fn member(&self, name: &str) -> Option<&MemberInfo> {
        self.members
            .iter()
            .find(|m| m.info.name == name)
            .map(|m| &m.info)
    }

    /// Reads one member.
    pub fn read(&self, value: &T, name: &str) -> Option<Result<Value, String>> {
        self.members
            .iter()
            .find(|m| m.info.name == name)
            .map(|m| (m.read)(value))
    }

    /// Everything the type shows of `value` at this level.
    pub fn snapshot(&self, value: &T) -> Snapshot {
        Snapshot {
            type_name: short_type_name(&self.name),
            members: self
                .members
                .iter()
                .map(|m| MemberSnapshot {
                    info: m.info.clone(),
                    value: (m.read)(value),
                })
                .collect(),
            is_list: false,
            len: self.members.len(),
        }
    }

    /// What is at the end of `path`, a list of member names to open one after the other,
    /// shown as [`snapshot`](Self::snapshot) shows an object.
    pub fn snapshot_at(&self, value: &T, path: &[String]) -> Result<Snapshot, String> {
        let Some((first, rest)) = path.split_first() else {
            return Ok(self.snapshot(value));
        };
        let member = self
            .members
            .iter()
            .find(|m| &m.info.name == first)
            .ok_or_else(|| format!("Member '{first}' not found on {}.", self.name))?;
        match &member.open {
            Some(open) => open(value, rest),
            None => Err(format!("{first} has no members.")),
        }
    }

    /// Writes `value` to the member at the end of `path`: the names of what to open one
    /// after the other, the last of them the member itself. A path to something that can't
    /// be written, or a value the member won't take, says why and changes nothing.
    pub fn write(&self, target: &mut T, path: &[String], value: Value) -> Result<(), String> {
        let Some((first, rest)) = path.split_first() else {
            return Err("Member name required.".to_owned());
        };
        let member = self
            .members
            .iter()
            .find(|m| &m.info.name == first)
            .ok_or_else(|| format!("Member '{first}' not found on {}.", self.name))?;
        match &member.write {
            Some(write) => write(target, rest, value),
            None => Err(format!("Member '{first}' is read-only.")),
        }
    }
}

fn parse_index(segment: &str) -> Result<usize, String> {
    segment
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| format!("'{segment}' isn't a list index. Expected [index]."))
}

fn list_snapshot<N: 'static>(ty: &InspectType<N>, list_name: &str, items: &[N]) -> Snapshot {
    let member = |i: usize| MemberSnapshot {
        info: MemberInfo {
            name: format!("[{i}]"),
            kind: ValueKind::Inside,
            type_name: short_type_name(&ty.name),
            declared_by: list_name.to_owned(),
            writable: false,
            hint: Hint::default(),
            nullable: false,
        },
        value: Ok(Value::Inside {
            type_name: short_type_name(&ty.name),
            count: ty.members.len(),
        }),
    };
    Snapshot {
        type_name: list_name.to_owned(),
        members: (0..items.len().min(MOST_ITEMS)).map(member).collect(),
        is_list: true,
        len: items.len(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inspect2d::value::{Number, NumberKind};
    use glam::Vec2;

    #[derive(Default)]
    struct Creature {
        health: f32,
        name: String,
        size: Vec2,
        walk_speed: f32,
        secret: i32,
        knock: Knockback,
        hits: Vec<Knockback>,
    }

    #[derive(Default)]
    struct Knockback {
        push: Vec2,
        stun: f32,
    }

    fn knockback() -> Arc<InspectType<Knockback>> {
        InspectType::new("Knockback")
            .field("Push", |k: &Knockback| k.push, |k, v| k.push = v)
            .field("Stun", |k: &Knockback| k.stun, |k, v| k.stun = v)
            .shared()
    }

    fn creature() -> InspectType<Creature> {
        InspectType::new("Creature")
            .field("Health", |c: &Creature| c.health, |c, v| c.health = v)
            .field("Name", |c: &Creature| c.name.clone(), |c, v| c.name = v)
            .read_only("Size", |c: &Creature| c.size)
            // a private field that asked to be shown, with its slider and another name
            .field(
                "walk_speed",
                |c: &Creature| c.walk_speed,
                |c, v| c.walk_speed = v,
            )
            .range(0.0, 400.0)
            .named("walk speed")
            .nested(
                "Knock",
                knockback(),
                |c: &Creature| &c.knock,
                |c: &mut Creature| &mut c.knock,
            )
            .nested_list(
                "Hits",
                knockback(),
                |c: &Creature| c.hits.as_slice(),
                |c: &mut Creature| c.hits.as_mut_slice(),
            )
            .group("Base")
            .read_only("Count", |c: &Creature| c.secret)
    }

    fn path(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|p| (*p).to_owned()).collect()
    }

    #[test]
    fn only_what_is_declared_is_found_and_what_can_be_set_says_so() {
        let ty = creature();
        let names: Vec<_> = ty.member_names().collect();
        assert!(names.contains(&"Health") && names.contains(&"walk speed"));
        assert!(!names.contains(&"secret"));
        assert!(ty.member("Health").unwrap().writable);
        assert!(!ty.member("Size").unwrap().writable);
        let hint = ty.member("walk speed").unwrap().hint;
        assert!(hint.has_range() && hint.min == 0.0 && hint.max == 400.0);
    }

    #[test]
    fn its_own_come_before_what_it_is_made_of_and_each_group_is_named() {
        let ty = creature();
        let snap = ty.snapshot(&Creature::default());
        assert_eq!(snap.members.first().unwrap().info.declared_by, "Creature");
        assert_eq!(snap.members.last().unwrap().info.declared_by, "Base");
    }

    #[test]
    fn a_value_is_written_to_a_field_and_a_read_only_one_refuses() {
        let ty = creature();
        let mut c = Creature::default();
        ty.write(
            &mut c,
            &path(&["walk speed"]),
            Value::Number(Number::Float(200.0)),
        )
        .unwrap();
        assert_eq!(c.walk_speed, 200.0);
        let refused = ty.write(&mut c, &path(&["Size"]), Value::Vec2(Vec2::ONE));
        assert!(refused.unwrap_err().contains("read-only"));
        let wrong = ty.write(&mut c, &path(&["Health"]), Value::Text("x".into()));
        assert!(wrong.is_err());
    }

    #[test]
    fn what_is_inside_is_changed_where_it_is() {
        let ty = creature();
        let mut c = Creature::default();
        c.hits.push(Knockback::default());
        ty.write(
            &mut c,
            &path(&["Knock", "Stun"]),
            Value::Number(Number::Float(0.5)),
        )
        .unwrap();
        assert_eq!(c.knock.stun, 0.5);
        ty.write(
            &mut c,
            &path(&["Hits", "[0]", "Push"]),
            Value::Vec2(Vec2::new(1.0, 2.0)),
        )
        .unwrap();
        assert_eq!(c.hits[0].push, Vec2::new(1.0, 2.0));
        let out = ty.write(
            &mut c,
            &path(&["Hits", "[3]", "Stun"]),
            Value::Number(Number::Float(1.0)),
        );
        assert!(out.unwrap_err().contains("must be between"));
    }

    #[test]
    fn a_level_down_is_opened_by_its_path() {
        let ty = creature();
        let mut c = Creature::default();
        c.hits.push(Knockback::default());
        c.hits.push(Knockback::default());
        let list = ty.snapshot_at(&c, &path(&["Hits"])).unwrap();
        assert!(list.is_list);
        assert_eq!(list.len, 2);
        let item = ty.snapshot_at(&c, &path(&["Hits", "[1]"])).unwrap();
        assert_eq!(item.type_name, "Knockback");
        assert!(ty.snapshot_at(&c, &path(&["Health"])).is_err());
        let _ = NumberKind::F32;
    }
}
