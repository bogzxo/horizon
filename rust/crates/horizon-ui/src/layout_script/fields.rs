//! What a field of a form has around it: the words over it that say what goes in it, and what is wrong with what is in it.
//!
//! `textbox { label: "Name", error: name_error }` becomes a small stack with the words, the box and the error in it. So every control
//! that takes a value has both in the same way, and the control itself knows nothing of them.
use horizon_hidl::Value;

use super::document::TreePart;

/// The parts that take a value and don't say themselves what it is.
const FIELDS: [&str; 7] = ["textbox", "text_area", "number_box", "dropdown", "selector", "slider", "code_editor"];

pub(super) const LABEL: &str = "the words over it that say what goes in it";
pub(super) const ERROR: &str = "what is wrong with what is in it, in red below it, nothing while it is right";

pub(super) fn is_one(kind: &str) -> bool {
    FIELDS.contains(&kind)
}

/// Where the part is and how much room it has, which is the stack's then.
const PLACE: [&str; 9] = ["anchor", "pivot", "pos", "fill", "min_size", "max_size", "visible", "layer", "z"];

/// The part with what is around it, or as it is if it has neither.
pub fn dressed(mut part: TreePart) -> TreePart {
    let is_of_field = |name: &str| matches!(name, "label" | "error");
    if !is_one(&part.kind) || !part.properties.iter().any(|(name, _)| is_of_field(name)) {
        return part;
    }
    let (own, mut rest): (Vec<_>, Vec<_>) = std::mem::take(&mut part.properties).into_iter().partition(|(name, _)| is_of_field(name));
    let words = |name: &str| own.iter().find(|(own, _)| own == name).and_then(|(_, value)| value.as_str()).filter(|text| !text.is_empty());
    let (label, error) = (words("label").map(str::to_owned), words("error").map(str::to_owned));
    let (mut around, inner): (Vec<_>, Vec<_>) = rest.drain(..).partition(|(name, _)| PLACE.contains(&name.as_str()));
    let fill = around.iter().find(|(name, _)| name == "fill").and_then(|(_, value)| value.as_str()).unwrap_or_default().to_owned();
    part.properties = inner;
    let has_width = matches!(part.property("size"), Some(Value::Vector(size)) if size.first().is_some_and(|&width| width > 0.0));
    if !has_width {
        // As wide as the words over it at the least.
        let own = if matches!(fill.as_str(), "both" | "vertical") { "both" } else { "horizontal" };
        part.properties.push(("fill".into(), text(own)));
    }
    around.push(("spacing".into(), Value::Number(4.0)));
    let words = |key: &str, says: String, role: &str| TreePart {
        key: key.into(),
        kind: "label".into(),
        name: None,
        properties: vec![("text".into(), Value::String(says)), ("ink_role".into(), text(role)), ("anchor".into(), text("left"))],
        unknown: vec![],
        children: vec![],
        at: part.at,
    };
    let (key, at) = (std::mem::replace(&mut part.key, "field".into()), part.at);
    let (over, below) = (label.map(|label| words("label", label, "muted")), error.map(|error| words("error", error, "danger")));
    let children = over.into_iter().chain([part]).chain(below).collect();
    TreePart { key, kind: "stack".into(), name: None, properties: around, unknown: vec![], children, at }
}

fn text(word: &str) -> Value {
    Value::String(word.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field(properties: &[(&str, &str)]) -> TreePart {
        let properties = properties.iter().map(|(name, value)| ((*name).to_owned(), text(value))).collect();
        TreePart { key: "3".into(), kind: "textbox".into(), name: Some("name".into()), properties, unknown: vec![], children: vec![], at: (4, 5) }
    }

    #[test]
    fn a_field_has_its_words_over_it_and_the_error_below() {
        let made = dressed(field(&[("label", "Name"), ("error", "Too short"), ("fill", "horizontal"), ("text", "A")]));
        let kinds: Vec<_> = made.children.iter().map(|child| (child.key.as_str(), child.kind.as_str())).collect();
        assert_eq!(kinds, [("label", "label"), ("field", "textbox"), ("error", "label")]);
        assert_eq!((made.key.as_str(), made.name.as_deref(), made.property("fill")), ("3", None, Some(&text("horizontal"))));
        let own = &made.children[1];
        assert_eq!((own.name.as_deref(), own.property("text"), own.property("fill")), (Some("name"), Some(&text("A")), Some(&text("horizontal"))));
    }

    #[test]
    fn the_box_stays_the_same_part_when_the_error_goes() {
        let made = dressed(field(&[("error", "")]));
        assert_eq!(made.children.iter().map(|child| child.key.as_str()).collect::<Vec<_>>(), ["field"]);
        let plain = field(&[("text", "A")]);
        assert_eq!(dressed(plain.clone()), plain);
    }
}
