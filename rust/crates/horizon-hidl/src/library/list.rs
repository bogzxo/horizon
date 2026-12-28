//! The methods of a list.
//!
//! Anything that calls back into the script (`map`, `sort(f)`) works on a copy of the items made first, so a callback
//! that changes the list can't trip the walk over it.

use std::{cell::RefCell, cmp::Ordering, rc::Rc};

use super::Args;
use crate::{interp::Interp, value::*};

pub(crate) const METHODS: &[&str] = &[
    "push",
    "pop",
    "insert",
    "remove",
    "remove_at",
    "clear",
    "contains",
    "index_of",
    "last_index_of",
    "join",
    "reverse",
    "copy",
    "slice",
    "sort",
    "map",
    "filter",
    "any",
    "all",
    "find",
    "find_index",
    "reduce",
    "sum",
    "unique",
    "flat",
    "each",
];

type List = Rc<RefCell<Items>>;

fn find(items: &[V], wanted: &V, last: bool) -> i64 {
    let position = if last {
        items.iter().rposition(|item| equal(item, wanted))
    } else {
        items.iter().position(|item| equal(item, wanted))
    };
    position.map_or(-1, |i| i as i64)
}

/// Numbers by value, texts by their characters, booleans false before true, anything else equal to everything.
fn compare(a: &V, b: &V) -> Ordering {
    match (a, b) {
        (V::Num(x), V::Num(y)) => x.partial_cmp(y).unwrap_or(Ordering::Equal),
        (V::Str(x), V::Str(y)) => x.as_bytes().cmp(y.as_bytes()),
        (V::Bool(x), V::Bool(y)) => x.cmp(y),
        _ => Ordering::Equal,
    }
}

/// A stable merge sort that never looks twice at a comparison, so a comparison that isn't consistent (numbers
/// against texts are "equal") can't make it misbehave.
fn merge_sort(order: &mut Vec<usize>, keys: &[&V]) {
    if order.len() < 2 {
        return;
    }
    let mut right = order.split_off(order.len() / 2);
    merge_sort(order, keys);
    merge_sort(&mut right, keys);
    let left = std::mem::take(order);
    let (mut l, mut r) = (left.into_iter().peekable(), right.into_iter().peekable());
    while let (Some(&a), Some(&b)) = (l.peek(), r.peek()) {
        if compare(keys[b], keys[a]) == Ordering::Less {
            order.push(b);
            r.next();
        } else {
            order.push(a);
            l.next();
        }
    }
    order.extend(l);
    order.extend(r);
}

pub(super) fn call(it: &mut Interp, list: &List, name: &str, args: &Args) -> Res<V> {
    let this = || V::List(list.clone());
    let snapshot = || list.borrow().0.clone();
    match name {
        "push" => {
            list.borrow_mut().extend(args.values.iter().cloned());
            Ok(this())
        }
        "pop" => Ok(list.borrow_mut().pop().unwrap_or(V::Null)),
        "insert" => {
            let mut items = list.borrow_mut();
            let at = args.integer(0)?.clamp(0, items.len() as i64) as usize;
            items.insert(at, args.get(1));
            drop(items);
            Ok(this())
        }
        "remove" => {
            let mut items = list.borrow_mut();
            let at = find(&items, &args.get(0), false);
            if at >= 0 {
                items.remove(at as usize);
            }
            Ok(V::Bool(at >= 0))
        }
        "remove_at" => {
            let mut items = list.borrow_mut();
            let mut at = args.integer(0)?;
            if at < 0 {
                at += items.len() as i64;
            }
            if at < 0 || at >= items.len() as i64 {
                return Err(args.wrong(format!(
                    "Index {} is out of range. The list has {} items.",
                    args.integer(0)?,
                    items.len()
                )));
            }
            Ok(items.remove(at as usize))
        }
        "clear" => {
            list.borrow_mut().clear();
            Ok(this())
        }
        "contains" => Ok(V::Bool(find(&list.borrow(), &args.get(0), false) >= 0)),
        "index_of" => Ok(V::Num(find(&list.borrow(), &args.get(0), false) as f64)),
        "last_index_of" => Ok(V::Num(find(&list.borrow(), &args.get(0), true) as f64)),
        "join" => {
            let separator = args.text_or(0, ", ")?;
            Ok(V::text(
                list.borrow()
                    .iter()
                    .map(text_of)
                    .collect::<Vec<_>>()
                    .join(separator),
            ))
        }
        "reverse" => {
            list.borrow_mut().reverse();
            Ok(this())
        }
        "copy" => Ok(V::list(snapshot())),
        "slice" => {
            let items = list.borrow();
            let from = args.integer_or(0, 0)?.clamp(0, items.len() as i64) as usize;
            let to = args
                .integer_or(1, items.len() as i64)?
                .clamp(from as i64, items.len() as i64) as usize;
            Ok(V::list(items[from..to].to_vec()))
        }
        "sort" => {
            // By what the items are, or by what a function says about each of them
            let items = snapshot();
            let keys: Vec<V> = if args.has(0) {
                let function = args.callable(0)?;
                items
                    .iter()
                    .map(|item| it.call_value(&function, vec![item.clone()]))
                    .collect::<Res<_>>()?
            } else {
                items.clone()
            };
            let key_refs: Vec<&V> = keys.iter().collect();
            let mut order: Vec<usize> = (0..items.len()).collect();
            merge_sort(&mut order, &key_refs);
            list.borrow_mut().0 = order.into_iter().map(|i| items[i].clone()).collect();
            Ok(this())
        }
        "map" => {
            let function = args.callable(0)?;
            let mut mapped = Vec::new();
            for item in snapshot() {
                mapped.push(it.call_value(&function, vec![item])?);
            }
            Ok(V::list(mapped))
        }
        "filter" => {
            let function = args.callable(0)?;
            let mut kept = Vec::new();
            for item in snapshot() {
                if is_truthy(&it.call_value(&function, vec![item.clone()])?) {
                    kept.push(item);
                }
            }
            Ok(V::list(kept))
        }
        // each(f) calls f on every item and hands the list back, for the end of a chain
        "each" => {
            let function = args.callable(0)?;
            for item in snapshot() {
                it.call_value(&function, vec![item])?;
            }
            Ok(this())
        }
        "any" => {
            let function = args.callable(0)?;
            for item in snapshot() {
                if is_truthy(&it.call_value(&function, vec![item])?) {
                    return Ok(V::Bool(true));
                }
            }
            Ok(V::Bool(false))
        }
        "all" => {
            let function = args.callable(0)?;
            for item in snapshot() {
                if !is_truthy(&it.call_value(&function, vec![item])?) {
                    return Ok(V::Bool(false));
                }
            }
            Ok(V::Bool(true))
        }
        // The first item a function says yes to, null for none, and where it is, -1 for nowhere
        "find" => {
            let function = args.callable(0)?;
            for item in snapshot() {
                if is_truthy(&it.call_value(&function, vec![item.clone()])?) {
                    return Ok(item);
                }
            }
            Ok(V::Null)
        }
        "find_index" => {
            let function = args.callable(0)?;
            for (i, item) in snapshot().into_iter().enumerate() {
                if is_truthy(&it.call_value(&function, vec![item])?) {
                    return Ok(V::Num(i as f64));
                }
            }
            Ok(V::Num(-1.0))
        }
        // reduce((total, item) => total + item, 0), the first item to start from when there's no second argument
        "reduce" => {
            let function = args.callable(0)?;
            let items = snapshot();
            let (mut total, start) = if args.len() > 1 {
                (args.get(1), 0)
            } else if let Some(first) = items.first() {
                (first.clone(), 1)
            } else {
                return Ok(V::Null);
            };
            for item in items.into_iter().skip(start) {
                total = it.call_value(&function, vec![total, item])?;
            }
            Ok(total)
        }
        // The numbers added up, or what a function says of each item added up
        "sum" => {
            let function = if args.has(0) {
                Some(args.callable(0)?)
            } else {
                None
            };
            let mut total = 0.0;
            for item in snapshot() {
                let value = match &function {
                    Some(f) => it.call_value(f, vec![item])?,
                    None => item,
                };
                match value {
                    V::Num(n) => total += n,
                    other => {
                        return Err(args.wrong(format!(
                            "only numbers can be summed, got {}.",
                            type_name(&other)
                        )));
                    }
                }
            }
            Ok(V::Num(total))
        }
        // Every item once, the first of each kept where it was
        "unique" => {
            let mut kept: Vec<V> = Vec::new();
            for item in snapshot() {
                if !kept.iter().any(|other| equal(other, &item)) {
                    kept.push(item);
                }
            }
            Ok(V::list(kept))
        }
        // The items of the lists in it put in their place, one level down
        "flat" => {
            let mut flat = Vec::new();
            for item in snapshot() {
                match item {
                    V::List(inner) => flat.extend(inner.borrow().iter().cloned()),
                    other => flat.push(other),
                }
            }
            Ok(V::list(flat))
        }
        other => Err(args.wrong(format!("a list has no member '{other}'."))),
    }
}
