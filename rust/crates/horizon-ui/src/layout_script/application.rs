//! What a layout has when it is the content of a window and doesn't say otherwise.
//!
//! In a game a layout lies over the scene, so a part is as big as what is in it and stands in the middle. The window of an application is
//! filled by its layout: what stands below each other begins at the left, a field is as wide as there is room, and a list or a
//! text takes the height that nobody else needs. Whatever the layout says itself counts.
use horizon_hidl::Value;

use super::document::TreePart;

/// As wide as there is room for, below each other.
const WIDE: [&str; 21] = [
    "textbox", "number_box", "slider", "dropdown", "progress_bar", "divider", "stack", "grid", "panel", "group", "collapsible", "form",
    "code", "breadcrumbs", "menu_bar", "title_bar", "status_bar", "segments", "graph", "sparks", "tab_strip",
];
/// Those that also take the height that is left.
const TALL: [&str; 8] = ["scroll", "list", "table", "tree_view", "code_editor", "text_area", "tabs", "dock_workspace"];
/// Those that take the room that is left beside others, without a width of their own.
const LONG: [&str; 1] = ["textbox"];
/// The room around what is in a window, and between two things in it.
const MARGIN: f64 = 16.0;
const GAP: f64 = 8.0;

/// Fills in what the layout of a window leaves open.
pub fn of_application(root: &mut TreePart) {
    put(root, "fill", || word("both"));
    if matches!(root.kind.as_str(), "stack" | "grid" | "panel") {
        put(root, "padding", || Value::Number(MARGIN));
    }
    settle(root);
}

fn settle(part: &mut TreePart) {
    let is_across = part.kind == "stack" && part.property("direction").and_then(Value::as_str) == Some("horizontal");
    let is_stretched = part.property("stretch") == Some(&Value::Bool(true));
    if matches!(part.kind.as_str(), "stack" | "grid") {
        put(part, "spacing", || Value::Number(GAP));
    }
    let (is_stack, is_around) = (part.kind == "stack", matches!(part.kind.as_str(), "scroll" | "panel" | "collapsible" | "window"));
    for child in &mut part.children {
        if is_stack || is_around {
            place(child, is_across, is_stretched, is_stack);
        }
        settle(child);
    }
}

fn place(child: &mut TreePart, is_across: bool, is_stretched: bool, shares: bool) {
    let says = |child: &TreePart, name: &str| child.property(name).is_some();
    if says(child, "anchor") || says(child, "pos") {
        return;
    }
    // In a stack only the side across counts. What stands alone in a part, as in a `scroll`, begins at its top.
    child.properties.push(("anchor".into(), word(if shares { "left" } else { "top_left" })));
    if says(child, "fill") {
        return;
    }
    let [width, height] = match child.property("size") {
        Some(Value::Vector(size)) => [0, 1].map(|axis| size.get(axis).is_some_and(|&side| side > 0.0)),
        _ => [false; 2],
    };
    // A field with words over it is a stack by now.
    let field = child.children.iter().find(|inner| inner.key == "field");
    let kind = field.map_or(child.kind.as_str(), |field| field.kind.as_str());
    let is_tall = TALL.contains(&kind) && !height && shares;
    let is_wide = !width && if is_across { LONG.contains(&kind) || TALL.contains(&kind) } else { WIDE.contains(&kind) || TALL.contains(&kind) };
    let fill = match (is_wide || is_stretched && !is_across, is_tall || is_stretched && is_across) {
        (true, true) => "both",
        (true, false) => "horizontal",
        (false, true) => "vertical",
        (false, false) => return,
    };
    child.properties.push(("fill".into(), word(fill)));
    // The box below the words has the height that they leave.
    if let Some(field) = child.children.iter_mut().find(|inner| inner.key == "field").filter(|_| is_tall) {
        field.properties.retain(|(name, _)| name != "fill");
        field.properties.push(("fill".into(), word("both")));
    }
}

fn put(part: &mut TreePart, name: &str, value: impl FnOnce() -> Value) {
    if part.property(name).is_none() {
        part.properties.push((name.to_owned(), value()));
    }
}

fn word(word: &str) -> Value {
    Value::String(word.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout_script::LayoutDocument;

    fn tree(source: &str) -> TreePart {
        let mut root = LayoutDocument::parse(source).unwrap().preview(&|_| Err("none".into())).unwrap().root;
        of_application(&mut root);
        root
    }

    fn fill(part: &TreePart) -> Option<&str> {
        part.property("fill").and_then(Value::as_str)
    }

    #[test]
    fn a_window_is_filled_and_a_list_takes_what_is_left() {
        let root = tree("layout\nstack { textbox { }, stack { direction: horizontal, textbox { }, button { } }, list { }, button { } }");
        assert_eq!(fill(&root), Some("both"));
        let [field, row, list, button] = &root.children[..] else { panic!() };
        assert_eq!([fill(field), fill(row), fill(list), fill(button)], [Some("horizontal"), Some("horizontal"), Some("both"), None]);
        assert_eq!([fill(&row.children[0]), fill(&row.children[1])], [Some("horizontal"), None]);
        assert_eq!(button.property("anchor"), Some(&word("left")));
    }

    #[test]
    fn a_text_with_words_over_it_takes_the_height_too() {
        let root = tree("layout\nstack { code_editor { label: \"Text\" } }");
        let [around] = &root.children[..] else { panic!() };
        assert_eq!((fill(around), fill(&around.children[1])), (Some("both"), Some("both")));
    }

    #[test]
    fn what_is_in_a_scroll_begins_at_its_top() {
        let root = tree("layout\nstack { scroll { stack { fill: horizontal, label { } } } }");
        let list = &root.children[0].children[0];
        assert_eq!((fill(list), list.property("anchor")), (Some("horizontal"), Some(&word("top_left"))));
    }

    #[test]
    fn what_the_layout_says_counts() {
        let root = tree("layout\nstack { size: (300, 200), padding: 0, list { size: (120, 0) }, textbox { anchor: right } }");
        assert_eq!(root.property("padding"), Some(&Value::Number(0.0)));
        let [list, field] = &root.children[..] else { panic!() };
        assert_eq!((fill(list), fill(field), field.property("anchor")), (Some("vertical"), None, Some(&word("right"))));
    }
}
