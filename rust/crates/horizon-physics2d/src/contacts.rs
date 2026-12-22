//! The contacts of a step and what becomes of them as events.

use std::collections::HashMap;

use crate::body::BodyHandle;
use crate::shape::Contact2D;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) struct ContactKey {
    pub a: BodyHandle,
    pub b: BodyHandle,
    pub is_trigger: bool,
}

/// Contacts in the order they were first recorded in a step. Events go out in this order, so the
/// same scene gives the same events in the same order on every run and every target.
#[derive(Default, serde::Serialize, serde::Deserialize)]
pub(crate) struct ContactSet {
    entries: Vec<(ContactKey, Contact2D)>,
    #[serde(skip)]
    index: HashMap<ContactKey, usize>,
}

impl ContactSet {
    pub fn insert_if_absent(&mut self, key: ContactKey, contact: Contact2D) {
        if let std::collections::hash_map::Entry::Vacant(slot) = self.index.entry(key) {
            slot.insert(self.entries.len());
            self.entries.push((key, contact));
        }
    }
    pub fn get(&self, key: &ContactKey) -> Option<&Contact2D> {
        self.index.get(key).map(|&i| &self.entries[i].1)
    }
    /// The index isn't in a snapshot.
    pub fn restore(&mut self) {
        self.index = self.entries.iter().enumerate().map(|(i, (key, _))| (*key, i)).collect();
    }
    pub fn contains(&self, key: &ContactKey) -> bool {
        self.index.contains_key(key)
    }
    pub fn iter(&self) -> impl Iterator<Item = &(ContactKey, Contact2D)> {
        self.entries.iter()
    }
    pub fn clear(&mut self) {
        self.entries.clear();
        self.index.clear();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[derive(serde::Serialize, serde::Deserialize)]
pub enum ContactPhase {
    Enter,
    Stay,
    Exit,
}

#[derive(Debug, Clone, Copy)]
#[derive(serde::Serialize, serde::Deserialize)]
pub struct ContactEvent {
    pub phase: ContactPhase,
    pub body: BodyHandle,
    pub contact: Contact2D,
}
