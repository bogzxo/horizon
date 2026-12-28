//! What the form says of itself for somebody who doesn't see it.
use horizon_core::Rect;

use super::{Part, PublishForm, PublishRun, StepState};
use crate::accessibility::{AccessNode, Role};

impl PublishForm {
    fn part_node(&self, part: Part, area: Rect) -> Option<AccessNode> {
        let button = |name: &str| AccessNode::new(Role::Button, name, area);
        Some(match part {
            Part::Close => button("Close"),
            Part::Place(at) => {
                let place = self.places.get(at)?;
                AccessNode::new(Role::RadioButton, &*place.name, area)
                    .with_value(&*place.end)
                    .describing(&*place.says)
                    .checked(at == self.chosen)
                    .placed(at, self.places.len())
                    .disabled(self.is_running())
            }
            Part::Folder => AccessNode::new(Role::TextInput, "Into the folder", area).with_value(self.folder.text()),
            Part::Browse => button("Browse"),
            Part::Choice(at) => {
                let choice = self.choices.get(at)?;
                AccessNode::new(Role::ComboBox, &*choice.name, area)
                    .with_value(choice.names.get(choice.chosen).map_or("", String::as_str))
                    .describing(&*choice.says)
            }
            // The choice says which one it is.
            Part::ChoiceName(..) => return None,
            Part::Check(at) => {
                let check = self.checks.get(at)?;
                button(&check.button).describing(&*check.says)
            }
            Part::Result(at) => button(&self.results().get(at)?.name),
            Part::Cancel => button(self.cancel_says()),
            Part::Publish => button(self.publish_says()).disabled(!self.can_publish()),
        })
    }

    pub(super) fn node(&self, bounds: Rect) -> AccessNode {
        let places = self.places(bounds);
        let mut nodes: Vec<_> = places.parts.iter().filter_map(|(part, area)| self.part_node(*part, *area)).collect();
        let row = |name: &str, value: &str, area: Rect| AccessNode::new(Role::Row, name, area).with_value(value);
        match &self.run {
            PublishRun::Runs => {
                let done = self.steps.iter().filter(|step| matches!(step.state, StepState::Done | StepState::Skipped)).count();
                let now = self.steps.iter().find(|step| step.state == StepState::Runs).map_or("", |step| &*step.name);
                let bar = AccessNode::new(Role::ProgressIndicator, "Publishing", places.right);
                nodes.push(bar.with_value(format!("{done} of {} steps", self.steps.len())).describing(now));
            }
            PublishRun::Ready => {
                nodes.extend(self.checks.iter().filter(|check| check.button.is_empty()).map(|check| row(&check.says, "", places.list)));
            }
            PublishRun::Done { title, says, .. } => nodes.push(AccessNode::new(Role::Status, &**title, places.list).describing(&**says)),
            PublishRun::Failed { title, says } => nodes.push(AccessNode::new(Role::Alert, &**title, places.list).describing(&**says)),
        }
        if let super::Package::Is { says, parts } = &self.package {
            let parts = parts.iter().map(|part| row(&part.name, &part.says, places.right));
            nodes.push(AccessNode::new(Role::Group, "In the package", places.right).with_value(&**says).with_children(parts));
        }
        AccessNode::new(Role::Dialog, self.title(), bounds).with_value(&*self.about).with_children(nodes)
    }
}
