//! What a layout shows, as the user interface of the engine takes it.
use hidl_runtime::{Closure, Root, Value as Given};
use hidl_std::ui::{Drawn, Part, Shown};
use hidl_syntax::layouts::{self, Property};
use horizon::ui::compositor::UiFit;
use horizon::ui::layout_script::{Design, LayoutTree, Said, TreePart, dressed, of_application};
use horizon_hidl::Value;

/// A function of the script that is called when somebody does something.
pub struct Call {
    pub function: Root<Closure>,
    /// The property that has changed, if that is why.
    pub property: Option<String>,
    gives: Gives,
}

/// The type of what the function gets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Gives {
    Nothing,
    Bool,
    Int,
    F32,
    F64,
    Text,
    /// Which one of the entries.
    Index,
    Color,
}

impl Call {
    /// What the function is called with.
    pub fn args(&self, said: &Said) -> Vec<Given> {
        let value = said.value.as_ref();
        let number = || value.and_then(Value::as_f64).unwrap_or_default();
        vec![match self.gives {
            Gives::Nothing => return vec![],
            Gives::Bool => Given::Bool(value == Some(&Value::Bool(true))),
            Gives::Int => Given::Int(number().round() as i64),
            Gives::F32 => Given::F32(number() as f32),
            Gives::F64 => Given::F64(number()),
            Gives::Text => Given::Text(value.and_then(Value::as_str).unwrap_or_default().into()),
            Gives::Index => Given::Int(said.index.map_or(-1, |index| index as i64)),
            Gives::Color => match value {
                Some(Value::Vector(lanes)) if lanes.len() == 4 => Given::Vec4([lanes[0], lanes[1], lanes[2], lanes[3]].into()),
                _ => Given::Null,
            },
        }]
    }

    /// What the property is now, for the layout that the window has.
    pub fn noted(&self, said: &Said) -> Option<Value> {
        match self.gives {
            Gives::Index => said.index.map(|index| Value::Number(index as f64)),
            _ => said.value.clone(),
        }
    }
}

/// A layout that can be shown.
pub struct Ready {
    pub tree: LayoutTree,
    pub theme: String,
    pub calls: Vec<Call>,
}

/// Gives what a layout shows, or what is wrong with it.
pub fn ready(drawn: Drawn) -> Result<Ready, String> {
    let root = drawn.root.ok_or("The layout is empty")?;
    let theme = root.properties.iter().find(|(name, _)| name == "theme").and_then(|(_, theme)| theme.text());
    let mut gives = vec![(None, Gives::Nothing); drawn.calls.len()];
    let mut tree = part(root, &mut gives)?;
    number(&mut tree, &mut 0);
    let design = design(&drawn.design)?;
    // One that is made for a screen of its own says where everything is.
    if design.is_none() {
        of_application(&mut tree);
    }
    let calls = drawn.calls.into_iter().zip(gives).map(|(function, (property, gives))| Call { function, property, gives });
    let calls = calls.collect();
    Ok(Ready { tree: LayoutTree { design, root: tree, problems: vec![] }, theme: theme.unwrap_or_default(), calls })
}

fn design(entries: &[(String, Shown)]) -> Result<Option<Design>, String> {
    let entry = |name: &str| entries.iter().find(|(own, _)| own == name).map(|(_, value)| value);
    if entries.is_empty() {
        return Ok(None);
    }
    let size = match entry("size") {
        Some(Shown::Vector(size)) if size.len() == 2 && size.iter().all(|side| *side > 0.0) => [size[0], size[1]],
        _ => return Err("`@design` must be a size, as in `size: (1600, 900)`".into()),
    };
    let fit = match entry("fit").and_then(Shown::text).as_deref() {
        Some("stretch") => UiFit::Stretch,
        _ => UiFit::Contain,
    };
    Ok(Some(Design { size: size.into(), fit }))
}

fn part(from: Part, calls: &mut [(Option<String>, Gives)]) -> Result<TreePart, String> {
    let known = layouts::part(&from.kind);
    let mut properties = Vec::with_capacity(from.properties.len() + 1);
    for (name, value) in from.properties.iter().filter(|(name, _)| name != "theme") {
        let property = known.and_then(|part| part.writable().find(|property| property.name == name));
        let written = written(name, property, value).map_err(|why| format!("Line {}: {why}", from.line))?;
        properties.extend(written.map(|value| (name.clone(), value)));
    }
    // One property says all that is called for it, the change of a variable first.
    let mut handlers: Vec<(&str, String)> = vec![];
    let mut add = |name: &'static str, call: usize| match handlers.iter_mut().find(|(own, _)| *own == name) {
        Some((_, all)) => all.push_str(&format!(",{call}")),
        None => handlers.push((name, call.to_string())),
    };
    for (name, call) in &from.held {
        let value = from.properties.iter().find(|(own, _)| own == name).map_or(&Shown::Null, |(_, value)| value);
        let gives = match value {
            _ if name == "index" => Gives::Index,
            Shown::Bool(_) => Gives::Bool,
            Shown::Int(_) => Gives::Int,
            Shown::F32(_) => Gives::F32,
            Shown::F64(_) => Gives::F64,
            Shown::Vector(_) => Gives::Color,
            _ if name == "color" => Gives::Color,
            _ => Gives::Text,
        };
        calls[*call] = (Some(name.clone()), gives);
        add("on_changed", *call);
    }
    let held = known.and_then(|part| part.writable().find(|property| part.held(property.name))).map(|property| property.name.to_owned());
    for (name, call) in &from.events {
        let says = known.and_then(|part| part.events().iter().find(|event| event.name == name)).map_or("", |event| event.says);
        let is_color = from.kind == "color_picker";
        let gives = match says {
            "" => Gives::Nothing,
            "bool" => Gives::Bool,
            "int" => Gives::Int,
            "text" => Gives::Text,
            _ if is_color => Gives::Color,
            _ => match from.properties.iter().find(|(name, _)| name == "value") {
                Some((_, Shown::Int(_))) => Gives::Int,
                Some((_, Shown::F64(_))) => Gives::F64,
                _ => Gives::F32,
            },
        };
        let (name, property) = match name.as_str() {
            "on_changed" => ("on_changed", held.clone()),
            "on_submitted" => ("on_submitted", None),
            "on_button" => ("on_button", None),
            "on_opened" => ("on_activated", None),
            "on_closed" => ("on_close", None),
            _ => ("on_pressed", None),
        };
        calls[*call] = (property, gives);
        add(name, *call);
    }
    properties.extend(handlers.into_iter().map(|(name, all)| (name.to_owned(), Value::String(all))));
    let children = from.children.into_iter().map(|child| part(child, calls)).collect::<Result<_, _>>()?;
    let name = Some(from.name).filter(|name| !name.is_empty());
    Ok(dressed(TreePart { key: from.key, kind: from.kind, name, properties, unknown: vec![], children, at: (from.line, 1) }))
}

/// Gives each part a place of its own. Two may stand in one line, and what stands in a loop is there many times.
fn number(part: &mut TreePart, last: &mut usize) {
    *last += 1;
    part.at.1 = *last;
    part.children.iter_mut().for_each(|child| number(child, last));
}

/// A value as the widgets take it, checked against what the property is. Nothing for `null`, which is as if the property weren't there.
fn written(name: &str, property: Option<&Property>, value: &Shown) -> Result<Option<Value>, String> {
    if *value == Shown::Null {
        return Ok(None);
    }
    let Some(property) = property else { return Ok(Some(plain(value))) };
    let wrong = || format!("'{name}' expects {}, got {}", what(property.ty), kind(value));
    Ok(Some(match property.ty {
        "color" => match value {
            Shown::Int(hex @ 0..=0xff_ffff) => color((*hex as u32) << 8 | 0xff),
            Shown::Text(text) => match text.strip_prefix('#').map(|hex| (hex.len(), u32::from_str_radix(hex, 16))) {
                Some((6, Ok(hex))) => color(hex << 8 | 0xff),
                Some((8, Ok(hex))) => color(hex),
                _ => return Err(property.no_color()),
            },
            Shown::Vector(lanes) if lanes.len() >= 3 => Value::Vector(lanes.clone()),
            _ => return Err(property.no_color()),
        },
        "text" => {
            let text = value.text().ok_or_else(wrong)?;
            if !property.words.is_empty() {
                property.takes(&text)?;
            }
            Value::String(text)
        }
        "number" => Value::Number(value.number().ok_or_else(wrong)?),
        "bool" => match value {
            Shown::Bool(is) => Value::Bool(*is),
            // How a panel of glass looks can be said by a name too.
            Shown::Text(_) | Shown::Word(_) if name == "glass" => plain(value),
            _ => return Err(wrong()),
        },
        _ => plain(value),
    }))
}

fn color(hex: u32) -> Value {
    Value::Vector(hex.to_be_bytes().iter().map(|byte| f32::from(*byte) / 255.0).collect())
}

fn plain(value: &Shown) -> Value {
    match value {
        Shown::Null => Value::Null,
        Shown::Bool(value) => Value::Bool(*value),
        Shown::Int(value) => Value::Number(*value as f64),
        Shown::F32(value) => Value::Number(f64::from(*value)),
        Shown::F64(value) => Value::Number(*value),
        Shown::Text(text) | Shown::Word(text) => Value::String(text.clone()),
        Shown::Vector(lanes) => Value::Vector(lanes.clone()),
        Shown::List(items) => Value::Array(items.iter().map(plain).collect()),
        Shown::Object(entries) => Value::Object(entries.iter().map(|(name, value)| (name.clone(), plain(value))).collect()),
    }
}

fn what(ty: &str) -> &str {
    match ty {
        "text" => "a text",
        "number" => "a number",
        "bool" => "true or false",
        ty => ty,
    }
}

fn kind(value: &Shown) -> &'static str {
    match value {
        Shown::Null => "null",
        Shown::Bool(_) => "true or false",
        Shown::Int(_) | Shown::F32(_) | Shown::F64(_) => "a number",
        Shown::Text(_) => "a text",
        Shown::Word(_) => "an enum value",
        Shown::Vector(_) => "a vector",
        Shown::List(_) => "a list",
        Shown::Object(_) => "an object",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field(kind: &str, properties: &[(&str, Shown)]) -> Part {
        let properties = properties.iter().map(|(name, value)| ((*name).to_owned(), value.clone())).collect();
        Part { kind: kind.into(), key: "1".into(), line: 3, properties, ..Part::default() }
    }

    #[test]
    fn a_variable_and_a_function_hear_of_the_same_change() {
        let mut from = field("textbox", &[("text", Shown::Text("a".into()))]);
        from.held.push(("text".into(), 1));
        from.events.push(("on_changed".into(), 0));
        let mut calls = vec![(None, Gives::Nothing); 2];
        let made = part(from, &mut calls).unwrap();
        assert_eq!(made.property("on_changed"), Some(&Value::String("1,0".into())));
        assert_eq!(calls, [(Some("text".to_owned()), Gives::Text), (Some("text".to_owned()), Gives::Text)]);
    }

    #[test]
    fn a_value_of_another_type_is_told_with_its_line() {
        let made = part(field("progress_bar", &[("progress", Shown::Text("half".into()))]), &mut []);
        assert_eq!(made.unwrap_err(), "Line 3: 'progress' expects a number, got a text");
        let made = part(field("label", &[("text", Shown::Null), ("color", Shown::Text("#ff000080".into()))]), &mut []).unwrap();
        assert_eq!(made.property("text"), None);
        assert_eq!(made.property("color"), Some(&color(0xff00_0080)));
    }
}
