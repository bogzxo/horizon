//! Occupied branches of the authored cut. A parent replaces only a full
//! set of four siblings. Holes and outlying objects remain independent.
use super::*;

pub(super) fn parent(key: Key) -> Key {
    let step = 2 << key.level;
    Key {
        x: key.x.div_euclid(step) * step,
        z: key.z.div_euclid(step) * step,
        level: key.level + 1,
    }
}

#[derive(Default)]
pub(super) struct Branches {
    pub roots: Vec<Key>,
    pub bounds: BTreeMap<Key, Bounds>,
}

impl Branches {
    pub fn new(leaves: &BTreeMap<Key, Bounds>) -> Self {
        let mut tree = Self::default();
        let mut current = leaves.clone();
        for _ in 0..3 {
            let mut next = BTreeMap::new();
            for (&key, &bounds) in &current {
                let p = parent(key);
                if next.contains_key(&p) {
                    continue;
                }
                if p.children().iter().all(|k| current.contains_key(k)) {
                    let mut covered = bounds;
                    for k in p.children() {
                        covered.include(current[&k]);
                    }
                    tree.bounds.insert(p, covered);
                    next.insert(p, covered);
                } else {
                    tree.roots.push(key);
                }
            }
            current = next;
        }
        tree.roots.extend(current.keys());
        tree
    }
}

pub(super) fn leaves(key: Key) -> impl Iterator<Item = Key> {
    let n = 1 << key.level;
    (key.z..key.z + n).flat_map(move |z| (key.x..key.x + n).map(move |x| Key { x, z, level: 0 }))
}

// Join a terrain only where the sections exactly cover a rectangle.
// Rotated and partial patches may have cuts that follow a staircase.
pub(super) fn joined(entries: &BTreeMap<Key, Vec<Entry>>, key: Key) -> Vec<Entry> {
    let mut patches = BTreeMap::<(usize, Option<usize>), Vec<Entry>>::new();
    let mut result = Vec::new();
    for &entry in leaves(key).flat_map(|k| &entries[&k]) {
        if entry.section.is_some() {
            patches
                .entry((entry.group.root, entry.group.child))
                .or_default()
                .push(entry);
        } else {
            result.push(entry);
        }
    }
    for pieces in patches.into_values() {
        let mut first = pieces[0];
        let whole = first.section.as_mut().unwrap();
        let quads = |a: Area| {
            let s = a.size() - 1;
            i64::from(s.x) * i64::from(s.y)
        };
        let mut count = 0;
        for entry in &pieces {
            let area = entry.section.unwrap();
            whole.min = whole.min.min(area.min);
            whole.max = whole.max.max(area.max);
            count += quads(area);
        }
        if count == quads(*whole) {
            result.push(first);
        } else {
            result.extend(pieces);
        }
    }
    result
}

impl Plan {
    /// All proxy keys affected by an edit in this cell, nearest first.
    /// An object which moves affects both its previous and its new branch.
    pub fn proxy_branch(&self, key: Key) -> Vec<Key> {
        if !self.entries.contains_key(&key) {
            return vec![];
        }
        let mut keys = vec![key];
        let mut k = key;
        while k.level < 3 {
            k = parent(k);
            if !leaves(k).all(|leaf| self.entries.contains_key(&leaf)) {
                break;
            }
            keys.push(k);
        }
        keys
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_leaf_edit_affects_one_path_even_across_zero() {
        let mut plan = plan(
            &SceneSpec::parse("scene 3d").unwrap(),
            &ScriptUses::default(),
        );
        let mut bounds = BTreeMap::new();
        let mut expected = Vec::new();
        for x in [-8, 0] {
            let root = Key { x, z: -8, level: 3 };
            expected.push(root);
            for key in leaves(root) {
                let pos = IVec2::new(key.x, key.z);
                let patch = Area::new(pos * 64, pos * 64 + 65);
                plan.entries.insert(
                    key,
                    vec![Entry {
                        group: Group {
                            root: 0,
                            child: None,
                        },
                        section: Some(patch),
                    }],
                );
                bounds.insert(
                    key,
                    Bounds {
                        min: key.min(),
                        max: key.min() + Vec2::splat(CELL),
                    },
                );
            }
            let group = joined(&plan.entries, root);
            assert_eq!(group.len(), 1);
            assert_eq!(group[0].section.unwrap().size(), IVec2::splat(513));
        }
        assert_eq!(Branches::new(&bounds).roots, expected);
        let edge = Key {
            x: -1,
            z: -1,
            level: 0,
        };
        let dirty = plan.proxy_branch(edge);
        assert_eq!(dirty.len(), 4);
        assert_eq!(dirty[3], expected[0]);
        assert!(dirty.iter().all(|k| leaves(*k).all(|leaf| leaf.x < 0)));
        bounds.remove(&edge);
        let cut = Branches::new(&bounds);
        assert!(cut.roots.contains(&expected[1]));
        assert!(!cut.roots.contains(&expected[0]));
        let occupied: HashSet<_> = cut.roots.into_iter().flat_map(leaves).collect();
        assert_eq!(occupied, bounds.keys().copied().collect());
    }
}
