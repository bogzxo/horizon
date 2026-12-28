//! What the form says of itself for somebody who doesn't see it.
use horizon_core::Rect;

use super::{OptionValue, Part, ProjectForm};
use crate::accessibility::{AccessNode, Role};

impl ProjectForm {
    fn part_node(&self, part: Part, area: Rect) -> Option<AccessNode> {
        let button = |name: &str| AccessNode::new(Role::Button, name, area);
        Some(match part {
            Part::Close => button("Close"),
            Part::Back => button("Back"),
            Part::Search => AccessNode::new(Role::SearchInput, "Search languages, project types and stacks", area).with_value(self.search.text()),
            Part::Row(at) => {
                let found = self.found.get(at)?;
                let language = &self.languages[found.language];
                let node = match found.of_type {
                    Some(one) => AccessNode::new(Role::ListBoxOption, &*language.types[one].name, area).with_value(&*language.name),
                    None => AccessNode::new(Role::ListBoxOption, &*language.name, area).with_value(&*language.state),
                };
                let about = found.of_type.map_or(&language.about, |one| &language.types[one].about);
                node.describing(&**about).selected(self.at == Some(at)).placed(at, self.found.len())
            }
            Part::Type(at) => {
                let types = &self.chosen_language()?.types;
                let one = types.get(at)?;
                AccessNode::new(Role::ListBoxOption, &*one.name, area)
                    .describing(&*one.about)
                    .selected(self.chosen == at)
                    .placed(at, types.len())
            }
            Part::Name => AccessNode::new(Role::TextInput, "Name", area).with_value(self.name.text()),
            Part::Word => AccessNode::new(Role::TextInput, "Identifier", area).with_value(self.word.text()),
            Part::Folder => {
                AccessNode::new(Role::TextInput, "Folder", area).with_value(self.folder.text()).describing(&*self.place.says)
            }
            Part::Browse => button("Browse"),
            Part::Instead => button(&self.instead_says()?),
            Part::GetTool => button(&self.chosen_language()?.missing.as_ref()?.button),
            Part::More => button("More").expanded(Some(self.more)),
            Part::Option(at) => {
                let options = self.options_now();
                let option = options.get(at)?;
                match &option.value {
                    OptionValue::Switch(is_on) => AccessNode::new(Role::Switch, &*option.name, area).checked(*is_on),
                    OptionValue::Text(text) => AccessNode::new(Role::TextInput, &*option.name, area).with_value(&**text),
                    OptionValue::Choice(names, chosen) => AccessNode::new(Role::ComboBox, &*option.name, area)
                        .with_value(names.get(*chosen).map_or("", String::as_str)),
                    OptionValue::Says(says) => AccessNode::new(Role::Label, &*option.name, area).with_value(&**says),
                }
            }
            // The option says which one it is.
            Part::OptionName(..) => return None,
            Part::Copy => button("Copy Commands"),
            Part::Output => button("Show Output"),
            Part::Cancel => button(self.cancel_says()),
            Part::Create => button(self.create_says()).disabled(!self.can_create()),
        })
    }

    pub(super) fn node(&self, bounds: Rect) -> AccessNode {
        let mut parts = self.places(bounds).parts;
        // The first field comes first, also for somebody who hears it.
        let last = |part: &Part| matches!(part, Part::Close | Part::Back | Part::Output | Part::Cancel | Part::Create);
        parts.sort_by_key(|(part, _)| last(part));
        let mut nodes: Vec<_> = parts.into_iter().filter_map(|(part, area)| self.part_node(part, area)).collect();
        if let Some(progress) = &self.progress {
            let share = progress.share.map(|share| format!("{:.0} %", share * 100.0));
            let bar = AccessNode::new(Role::ProgressIndicator, &*progress.title, bounds);
            nodes.push(bar.with_value(share.unwrap_or_default()).describing(&*progress.says));
        }
        if let Some((why, more)) = &self.failed {
            nodes.push(AccessNode::new(Role::Alert, &**why, bounds).describing(&**more));
        }
        AccessNode::new(Role::Dialog, "New Project", bounds)
            .with_value(self.chosen_language().map_or("", |language| &*language.name))
            .with_children(nodes)
    }
}
