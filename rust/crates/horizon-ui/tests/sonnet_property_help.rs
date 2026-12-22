//! The help for the properties of a layout (C# `UIPropertyHelpTests`): every property the script layer takes says what
//! it does, read off the script layer itself rather than from a list kept beside the help.

use horizon_ui::layout_script::{
    EVENT_PROPERTIES, KINDS, LayoutEvent, describe_property, kind_properties, knows_property,
};

#[test]
fn every_property_a_kind_takes_says_what_it_does() {
    let mut unexplained = Vec::new();
    for kind in KINDS {
        let properties = kind_properties(kind).unwrap_or_else(|| panic!("{kind} is not a kind"));
        assert!(
            !properties.is_empty(),
            "{kind} told the script layer's check of its properties nothing, so none of them are checked"
        );
        for name in &properties {
            // What it is put inside of is said by where it is in an editor, nobody edits it as a property.
            if name != "parent" && describe_property(Some(kind), name).is_empty() {
                unexplained.push(format!("{kind}.{name}"));
            }
        }
    }
    assert!(
        unexplained.is_empty(),
        "nothing to say about {}",
        unexplained.join(", ")
    );
}

#[test]
fn every_handler_a_layout_can_name_says_when_it_runs() {
    for name in EVENT_PROPERTIES {
        assert!(
            LayoutEvent::from_property(name).is_some(),
            "{name} is not a handler"
        );
        assert!(!describe_property(None, name).is_empty(), "{name}");
    }
}

#[test]
fn every_kind_in_the_list_is_one_the_script_layer_makes() {
    for kind in KINDS {
        let mut ui = horizon_ui::Ui::new();
        let source = format!("let made = compositor.{kind}({{}});");
        let said = horizon_ui::layout_script::ScriptedLayout::load(
            &mut ui,
            &source,
            "kind",
            Default::default(),
        )
        .err()
        .unwrap_or_default();
        assert!(
            !said.contains("unknown compositor function"),
            "{kind}: {said}"
        );
    }
    assert!(kind_properties("not_a_kind").is_none());
}

#[test]
fn a_kind_can_mean_something_else_by_a_name() {
    assert_ne!(
        describe_property(Some("slider"), "value"),
        describe_property(Some("selector"), "value")
    );
    assert_eq!(
        describe_property(None, "pos"),
        describe_property(Some("button"), "pos")
    );
    assert!(describe_property(Some("button"), "nothing_is_called_this").is_empty());
    assert!(!describe_property(Some("title_bar"), "height").is_empty());
    assert_ne!(
        describe_property(Some("title_bar"), "height"),
        describe_property(None, "height")
    );
    assert!(knows_property("pos"));
    assert!(!knows_property("nothing_is_called_this"));
}
