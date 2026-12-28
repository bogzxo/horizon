//! What the page of settings says of itself for somebody who doesn't see it.
use horizon_core::Rect;
use horizon_graphics::Font;
use horizon_hidl::Value;

use super::around::PageButton;
use super::model::{SettingKind, UiSetting, said};
use super::page::{Entry, SettingsPage, Target};
use super::said::resolved;
use crate::accessibility::{AccessNode, Role};

const fn role_of(setting: &UiSetting) -> Role {
    match setting.kind {
        _ if setting.buttons_only => Role::Group,
        SettingKind::Flag => Role::Switch,
        SettingKind::Number | SettingKind::Whole if setting.slider => Role::Slider,
        SettingKind::Number | SettingKind::Whole => Role::SpinButton,
        SettingKind::Text | SettingKind::Shortcut => Role::TextInput,
        SettingKind::Secret => Role::PasswordInput,
        SettingKind::Choice | SettingKind::Cards => Role::ComboBox,
        SettingKind::Flags | SettingKind::Vec | SettingKind::List | SettingKind::Pairs => Role::Group,
    }
}

impl SettingsPage {
    fn setting_node(&self, index: usize, place: Rect) -> AccessNode {
        let setting = &self.settings[index];
        let value = self.values.get(&setting.key);
        let says = match value {
            _ if setting.kind == SettingKind::Secret => String::new(),
            Some(Value::Number(number)) if setting.unit.is_empty() || setting.slider => said(setting, *number as f32),
            Some(Value::Number(number)) => format!("{} {}", setting.number_text(*number as f32), setting.unit),
            Some(Value::String(chosen)) if !setting.choices.is_empty() => setting.label_of(chosen),
            Some(Value::String(text)) => text.clone(),
            Some(Value::Bool(_) | Value::Null) | None => String::new(),
            Some(other) => horizon_hidl::write_value(other),
        };
        let off = self.disabled_reason(&setting.key);
        let why = off.clone().unwrap_or_default();
        let mut node = AccessNode::new(role_of(setting), resolved(&setting.title), place)
            .with_value(says)
            .describing(if why.is_empty() { resolved(&self.help_for(setting)).into_owned() } else { why })
            .disabled(off.is_some());
        if let (SettingKind::Flag, Some(Value::Bool(is_on))) = (setting.kind, value) {
            node = node.checked(*is_on);
        }
        if setting.buttons.is_empty() {
            return node;
        }
        let font = Font::ui();
        let geo = self.row_geo(index, place, &font);
        let buttons = self.row_parts(index, place, &geo, &font).into_iter().filter_map(|(target, place)| match target {
            Target::Button(at) => Some(AccessNode::new(Role::Button, resolved(setting.buttons.get(at)?), place)),
            _ => None,
        });
        node.with_children(buttons)
    }

    fn row_nodes(&self, bounds: Rect) -> Vec<AccessNode> {
        let rows = self.visible_entries(bounds, &Font::ui()).into_iter().filter_map(|(at, place)| match &self.entries[at] {
            Entry::Heading(group) => Some(AccessNode::new(Role::Heading, resolved(&self.group_title(group)), place)),
            Entry::Row(index) => Some(self.setting_node(*index, place)),
            Entry::Advanced(group) => {
                let is_open = self.advanced_open.contains(group);
                Some(AccessNode::new(Role::Button, resolved(&self.texts.advanced), place).expanded(Some(is_open)))
            }
            Entry::Nothing => Some(AccessNode::new(Role::Status, self.nothing_text(), place)),
            Entry::Panel(at) => self.panels[*at].content.access_node(place).map(|mut node| {
                node.lose_focus();
                node
            }),
        });
        rows.collect()
    }

    /// The scopes, the links and the buttons that stand around the rows.
    fn around_nodes(&self, bounds: Rect, links: Option<Rect>) -> Vec<AccessNode> {
        let head = self.head(bounds);
        let (names, chosen) = self.scopes();
        let scopes = head.as_ref().and_then(|head| head.scopes).map_or_else(Vec::new, |scopes| self.scope_rects(scopes));
        let scopes = names.iter().zip(scopes).enumerate();
        let scopes = scopes.map(|(at, (name, place))| {
            AccessNode::new(Role::RadioButton, resolved(name), place).selected(at == chosen).placed(at, names.len())
        });
        let button = |(said, place): (&PageButton, Rect)| AccessNode::new(Role::Button, resolved(&said.text), place);
        let links = links.map_or_else(Vec::new, |links| self.link_rects(links));
        let foot = self.foot(bounds);
        let says = foot.filter(|_| !self.around.says.is_empty());
        let foot = foot.map_or_else(Vec::new, |foot| self.foot_buttons(foot));
        let close = head.as_ref().and_then(|head| head.close);
        let mut nodes: Vec<_> = scopes.collect();
        nodes.extend(self.around.links.iter().zip(links).map(button));
        nodes.extend(says.map(|foot| AccessNode::new(Role::Status, resolved(&self.around.says), foot)));
        nodes.extend(self.around.foot.iter().zip(foot).map(button));
        nodes.extend(close.map(|place| AccessNode::new(Role::Button, resolved(&self.texts.close_tooltip), place)));
        nodes
    }

    pub(super) fn node(&self, bounds: Rect) -> AccessNode {
        let frame = self.frame(bounds);
        let search = AccessNode::new(Role::SearchInput, resolved(&self.texts.search_placeholder), frame.search);
        let sections = frame.nav.map(|nav| {
            let items = self.nav_items();
            let places = self.nav_rects(nav, &items);
            let rows = items.iter().zip(places).filter(|(_, place)| place.bottom() > nav.y && place.y < nav.bottom());
            let rows = rows.map(|(item, place)| {
                let changed = if item.count > 0 { format!("{} changed", item.count) } else { String::new() };
                AccessNode::new(Role::TreeItem, &*item.label, place)
                    .with_value(changed)
                    .selected(item.lit)
                    .expanded(item.folded.map(|is_folded| !is_folded))
                    .at_level(usize::from(item.indent))
            });
            AccessNode::new(Role::Tree, "Sections", nav).with_children(rows)
        });
        AccessNode::new(Role::Dialog, resolved(&self.title), bounds)
            .with_children([search.with_value(self.search_text()).describing(self.found_text())])
            .with_children(sections)
            .with_children(self.row_nodes(bounds))
            .with_children(self.around_nodes(bounds, frame.links))
    }
}
