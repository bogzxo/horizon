//! The layers of a project by name. `project.hor` lists them, and the first one is layer 1.

use std::borrow::Cow;

use horizon_hidl::Value;

/// How many layers there are, which is how many bits a set of them has.
pub(crate) const LAYERS: usize = 32;

/// Every layer, in one word.
pub(crate) const ALL: &str = "all";

/// What a property that takes layers holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LayerUse {
    /// The number of one layer.
    Number,
    /// The bits of any number of layers, as one number.
    Bits,
    /// A list of numbers, or [`ALL`]. The 3D components have these.
    #[cfg_attr(not(feature = "nanite"), allow(dead_code))]
    List,
}

/// The layers that a `project.hor` names, for [`Registry::set_layers`](super::Registry::set_layers).
pub fn project_layers(manifest: &str) -> Vec<String> {
    manifest_list(manifest, "layers")
}

/// The tags that a `project.hor` names.
pub fn project_tags(manifest: &str) -> Vec<String> {
    manifest_list(manifest, "tags")
}

/// The names in `name: [a, b, ...]` of a `project.hor` manifest, each once. Comments and texts are passed over.
pub(crate) fn manifest_list(manifest_text: &str, name: &str) -> Vec<String> {
    let mut words = Words { rest: manifest_text };
    while let Some(word) = words.next() {
        if word != name {
            continue;
        }
        let mut after = Words { rest: words.rest };
        if after.next() != Some(":") || after.next() != Some("[") {
            continue;
        }
        let mut out: Vec<String> = Vec::new();
        for word in after.take_while(|word| *word != "]") {
            let name = word.trim_matches(['"', '\'']).trim();
            if !matches!(name, "" | "," | "]") && !out.iter().any(|existing| existing == name) {
                out.push(name.to_owned());
            }
        }
        return out;
    }
    Vec::new()
}

/// The words, texts with their quotes, and single marks of a manifest.
struct Words<'a> {
    rest: &'a str,
}

impl<'a> Iterator for Words<'a> {
    type Item = &'a str;

    fn next(&mut self) -> Option<&'a str> {
        loop {
            self.rest = self.rest.trim_start();
            let Some(comment) = self.rest.strip_prefix("//") else { break };
            self.rest = comment.split_once('\n').map_or("", |(_, rest)| rest);
        }
        let first = self.rest.chars().next()?;
        let length = match first {
            '"' | '\'' => self.rest[1..].find(first).map_or(self.rest.len(), |end| end + 2),
            _ if is_word(first) => self.rest.find(|c| !is_word(c)).unwrap_or(self.rest.len()),
            _ => first.len_utf8(),
        };
        let (word, rest) = self.rest.split_at(length);
        self.rest = rest;
        Some(word)
    }
}

/// `a-b` and `a.b` are one name, as they always were.
fn is_word(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '-' | '.')
}

/// The number of the layer `name`, from 1 on. `names` are the project's, if it is known.
pub(crate) fn number_of(names: Option<&[String]>, name: &str) -> Result<u32, String> {
    let Some(names) = names.filter(|names| !names.is_empty()) else {
        return Err(format!(
            "the project has no layer names yet, so '{name}' must be a number from 1 to {LAYERS}"
        ));
    };
    match names.iter().position(|known| known == name) {
        Some(index) if index < LAYERS => Ok(index as u32 + 1),
        Some(_) => Err(format!("'{name}' is not among the first {LAYERS} layers, and there are no more")),
        None => Err(format!("project.hor has no layer '{name}', it has {}", names.join(", "))),
    }
}

/// `value` with the names of layers replaced by their numbers. Everything else stays as it is, for the
/// property to read or refuse.
pub(crate) fn resolve<'a>(
    names: Option<&[String]>,
    used: LayerUse,
    value: &'a Value,
) -> Result<Cow<'a, Value>, String> {
    let number = |value: &Value| match value {
        Value::String(name) => number_of(names, name).map(|n| Value::Number(n.into())),
        other => Ok(other.clone()),
    };
    let list = match value {
        Value::String(name) if used == LayerUse::Number => {
            return number_of(names, name).map(|n| Cow::Owned(Value::Number(n.into())));
        }
        Value::String(name) if name == ALL => {
            return Ok(match used {
                LayerUse::Bits => Cow::Owned(Value::Number(u32::MAX.into())),
                _ => Cow::Borrowed(value),
            });
        }
        Value::String(_) => vec![number(value)?],
        Value::Array(list) if used == LayerUse::Bits || list.iter().any(|v| matches!(v, Value::String(_))) => {
            list.iter().map(number).collect::<Result<_, _>>()?
        }
        _ => return Ok(Cow::Borrowed(value)),
    };
    if used != LayerUse::Bits {
        return Ok(Cow::Owned(Value::Array(list)));
    }
    let mut bits = 0u32;
    for layer in list {
        match layer {
            Value::Number(n) if n.fract() == 0.0 && (1.0..=LAYERS as f64).contains(&n) => bits |= 1 << (n as u32 - 1),
            Value::Number(n) => return Err(format!("there is no layer {n}, they go from 1 to {LAYERS}")),
            _ => return Err("a layer is a name or a number".into()),
        }
    }
    Ok(Cow::Owned(Value::Number(bits.into())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_manifest_may_be_written_in_any_layout() {
        let several = "project {\n  // layers: [no]\n  title: \"layers: [no]\",\n  layers: [world, // the first\n    \"actors\",\n    world,\n    far-away\n  ],\n  tags: [],\n}";
        assert_eq!(project_layers(several), ["world", "actors", "far-away"]);
        assert!(manifest_list(several, "tags").is_empty());
        assert_eq!(project_layers("project { my_layers: [a], layers : [ b , c ] }"), ["b", "c"]);
        for broken in ["", "layers", "layers: a", "layers: [", "layers: [\"a"] {
            assert!(project_layers(broken).len() < 2, "{broken}");
        }
        assert_eq!(manifest_list("actions: [move_x", "actions"), ["move_x"]);
    }

    #[test]
    fn names_become_numbers_and_wrong_ones_are_errors() {
        let names = ["world".to_owned(), "actors".to_owned(), "camera_blockers".to_owned()];
        let names = Some(&names[..]);
        let text = |name: &str| Value::String(name.into());
        let list = |items: &[Value]| Value::Array(items.to_vec());
        let read = |used, value: &Value| resolve(names, used, value).map(Cow::into_owned);
        let number = |n: f64| Ok(Value::Number(n));

        assert_eq!(read(LayerUse::Number, &text("actors")), number(2.0));
        assert_eq!(read(LayerUse::Number, &Value::Number(7.0)), number(7.0));
        assert!(read(LayerUse::Number, &text(ALL)).is_err());
        assert_eq!(read(LayerUse::Bits, &text("camera_blockers")), number(4.0));
        assert_eq!(read(LayerUse::Bits, &list(&[text("world"), Value::Number(3.0)])), number(5.0));
        assert_eq!(read(LayerUse::Bits, &text(ALL)), number(u32::MAX.into()));
        assert_eq!(read(LayerUse::Bits, &Value::Number(6.0)), number(6.0));
        assert_eq!(read(LayerUse::List, &text("actors")), Ok(list(&[Value::Number(2.0)])));
        assert_eq!(read(LayerUse::List, &text(ALL)), Ok(text(ALL)));

        for used in [LayerUse::Number, LayerUse::Bits, LayerUse::List] {
            let error = read(used, &text("actor")).unwrap_err();
            assert!(error.contains("'actor'") && error.contains("world, actors, camera_blockers"), "{error}");
            assert!(resolve(None, used, &text("actors")).unwrap_err().contains("no layer names yet"));
        }
        assert!(read(LayerUse::Bits, &list(&[Value::Number(33.0)])).unwrap_err().contains("no layer 33"));
        let many: Vec<String> = (0..40).map(|n| format!("l{n}")).collect();
        assert_eq!(number_of(Some(&many), "l31"), Ok(32));
        assert!(number_of(Some(&many), "l32").is_err());
    }
}
