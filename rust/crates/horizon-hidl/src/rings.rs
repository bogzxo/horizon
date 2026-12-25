//! Lets go of scopes that hold each other.
//!
//! A function holds the scope it was made in, and a list in an outer scope may hold the function. Counting the
//! holders of one scope says nothing about such a ring. Here all scopes that were kept are looked at together with
//! what is in them: whoever has more holders than there are among these is held from outside, and so is what it
//! leads to. The rest is only held by itself.

use std::{collections::HashMap, rc::Rc};

use crate::value::{Env, V, empty};

/// How many things that can hold others one look finds. What is in a list or an object that has more values than are
/// left of these counts as held from outside.
const MOST: usize = 1 << 16;

/// Something that can be part of a ring.
#[derive(Clone)]
enum Part {
    Scope(Env),
    Value(V),
}

struct Node {
    part: Part,
    /// How many others here hold it.
    inside: usize,
    /// Those it holds, as often as it does.
    to: Vec<usize>,
}

#[derive(Default)]
struct Graph {
    nodes: Vec<Node>,
    by_address: HashMap<*const (), usize>,
}

impl Graph {
    /// The place of a part, which is put in when it isn't there.
    fn place(&mut self, address: *const (), part: impl FnOnce() -> Part) -> usize {
        *self.by_address.entry(address).or_insert_with(|| {
            self.nodes.push(Node { part: part(), inside: 0, to: Vec::new() });
            self.nodes.len() - 1
        })
    }

    /// The place of what a value holds on to, if it is something with holders to count that can hold others.
    fn value(&mut self, v: &V) -> Option<usize> {
        let address = match v {
            V::Func(closure) => Rc::as_ptr(closure).cast(),
            V::List(items) => Rc::as_ptr(items).cast(),
            V::Obj(map) => Rc::as_ptr(map).cast(),
            V::Builtin(builtin) if builtin.recv.is_some() => Rc::as_ptr(builtin).cast(),
            _ => return None,
        };
        Some(self.place(address, || Part::Value(v.clone())))
    }

    /// Notes which others the part at a place holds and returns how many. A list or an object with more than `most`
    /// values is not looked into.
    fn follow(&mut self, at: usize, most: usize) -> usize {
        let mut to = Vec::new();
        let mut scope = None;
        match self.nodes[at].part.clone() {
            Part::Scope(env) => {
                if let Ok(vars) = env.vars.try_borrow() {
                    to.extend(vars.iter().filter_map(|(_, slot)| self.value(&slot.value)));
                }
                scope.clone_from(&env.parent);
            }
            Part::Value(V::Func(closure)) => scope = Some(closure.env.clone()),
            Part::Value(V::List(items)) => {
                if let Some(items) = items.try_borrow().ok().filter(|items| items.len() <= most) {
                    to.extend(items.iter().filter_map(|item| self.value(item)));
                }
            }
            Part::Value(V::Obj(map)) => {
                if let Some(map) = map.try_borrow().ok().filter(|map| map.len() <= most) {
                    to.extend(map.iter().filter_map(|(_, item)| self.value(item)));
                }
            }
            Part::Value(V::Builtin(builtin)) => to.extend(builtin.recv.as_ref().and_then(|v| self.value(v))),
            Part::Value(_) => {}
        }
        // Only scopes that have run are in question, and those are here from the beginning.
        to.extend(scope.and_then(|env| self.by_address.get(&Rc::as_ptr(&env).cast())));
        for &other in &to {
            self.nodes[other].inside += 1;
        }
        let count = to.len();
        self.nodes[at].to = to;
        count
    }
}

impl Node {
    /// Whether something that isn't here holds it.
    fn is_held(&self) -> bool {
        // One is the node's own.
        let holders = match &self.part {
            Part::Scope(env) => Rc::strong_count(env),
            Part::Value(V::Func(closure)) => Rc::strong_count(closure),
            Part::Value(V::List(items)) => Rc::strong_count(items),
            Part::Value(V::Obj(map)) => Rc::strong_count(map),
            Part::Value(V::Builtin(builtin)) => Rc::strong_count(builtin),
            Part::Value(_) => return true,
        } - 1;
        holders > self.inside
    }
}

/// Empties the scopes that nothing but themselves and what is in them holds on to. Each has run already.
pub(crate) fn let_go_together(scopes: Vec<Env>) {
    let mut graph = Graph::default();
    for scope in scopes {
        graph.place(Rc::as_ptr(&scope).cast(), || Part::Scope(scope));
    }
    let count = graph.nodes.len();
    let (mut at, mut left) = (0, MOST);
    while at < graph.nodes.len() {
        left = left.saturating_sub(graph.follow(at, left));
        at += 1;
    }
    let mut held: Vec<bool> = graph.nodes.iter().map(Node::is_held).collect();
    let mut next: Vec<usize> = (0..held.len()).filter(|&at| held[at]).collect();
    while let Some(at) = next.pop() {
        for &other in &graph.nodes[at].to {
            if !std::mem::replace(&mut held[other], true) {
                next.push(other);
            }
        }
    }
    for (node, held) in graph.nodes[..count].iter().zip(held) {
        if let Part::Scope(env) = &node.part
            && !held
        {
            empty(env);
        }
    }
}
