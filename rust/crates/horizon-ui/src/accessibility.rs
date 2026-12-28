//! What a control is, what it is called and what it holds, as data that a program can read: a screen reader, a test, an agent.
//!
//! A [`Widget`](crate::Widget) says it with [`Widget::access_node`](crate::Widget::access_node), and
//! [`Ui::access_tree`](crate::Ui::access_tree) has all of it that can be seen. The roles are those of the crate `accesskit`, so that
//! a bridge to the screen readers of a system can hand them on as they are.
//!
//! What a control only shows by its place or its color belongs here in words: a red point is a `value` or a `description`, a row that
//! stands in is a `level`.
use horizon_core::Rect;

/// What kind of control it is. A screen reader says it, and knows by it which keys lead through it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Role {
    /// Some controls that belong together.
    #[default]
    Group,
    Alert,
    AlertDialog,
    Button,
    Canvas,
    Cell,
    CheckBox,
    ColumnHeader,
    ComboBox,
    Dialog,
    Document,
    Heading,
    Image,
    Label,
    Link,
    /// Rows of which one is chosen at a time.
    ListBox,
    ListBoxOption,
    Log,
    Menu,
    MenuBar,
    MenuItem,
    MenuItemCheckBox,
    MultilineTextInput,
    PasswordInput,
    ProgressIndicator,
    RadioButton,
    Row,
    SearchInput,
    Slider,
    SpinButton,
    Splitter,
    Status,
    Switch,
    Tab,
    TabList,
    TabPanel,
    Table,
    Terminal,
    TextInput,
    Toolbar,
    Tooltip,
    Tree,
    TreeItem,
    Window,
}

impl Role {
    /// Whether somebody can do something with it, so that it needs a name.
    #[must_use]
    pub const fn is_for_use(self) -> bool {
        !matches!(
            self,
            Self::Group
                | Self::Canvas
                | Self::Cell
                | Self::Document
                | Self::Label
                | Self::Log
                | Self::Row
                | Self::Status
                | Self::Toolbar
                | Self::Window
        )
    }
}

/// A control, or a part of one that can be used by itself, such as a row of a list.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AccessNode {
    pub role: Role,
    /// What it is called. Read out first, so without what kind of control it is.
    pub name: String,
    /// What it holds now: the text of a field, "40 %" of a slider, "failed" of a test.
    pub value: String,
    /// What else there is to say about it, after the rest.
    pub description: String,
    /// The keys that do the same.
    pub keys: String,
    /// Where it is, in the window it is shown in.
    pub bounds: Rect,
    /// For what can be switched on and off.
    pub is_checked: Option<bool>,
    /// It is the chosen one of its kind.
    pub is_selected: bool,
    /// For what opens and closes.
    pub is_expanded: Option<bool>,
    pub is_disabled: bool,
    /// It has the keyboard. The [`Ui`](crate::Ui) says so. A part of a control says it as if the control had the keyboard, and the
    /// [`Ui`](crate::Ui) takes that back while it hasn't.
    pub is_focused: bool,
    /// How deep it lies in a tree, 0 at the top.
    pub level: usize,
    /// Which one it is, counted from 0, and of how many. A long list gives only the rows in sight, and this says where they are.
    pub place: Option<(usize, usize)>,
    pub children: Vec<AccessNode>,
}

impl AccessNode {
    #[must_use]
    pub fn new(role: Role, name: impl Into<String>, bounds: Rect) -> Self {
        Self {
            role,
            name: name.into(),
            bounds,
            ..Self::default()
        }
    }

    #[must_use]
    pub fn with_value(mut self, value: impl Into<String>) -> Self {
        self.value = value.into();
        self
    }

    #[must_use]
    pub fn describing(mut self, description: impl Into<String>) -> Self {
        self.description = description.into();
        self
    }

    #[must_use]
    pub fn with_keys(mut self, keys: impl Into<String>) -> Self {
        self.keys = keys.into();
        self
    }

    #[must_use]
    pub fn checked(mut self, is_checked: bool) -> Self {
        self.is_checked = Some(is_checked);
        self
    }

    #[must_use]
    pub fn selected(mut self, is_selected: bool) -> Self {
        self.is_selected = is_selected;
        self
    }

    /// `None` for what doesn't open.
    #[must_use]
    pub fn expanded(mut self, is_expanded: Option<bool>) -> Self {
        self.is_expanded = is_expanded;
        self
    }

    #[must_use]
    pub fn disabled(mut self, is_disabled: bool) -> Self {
        self.is_disabled = is_disabled;
        self
    }

    #[must_use]
    pub fn at_level(mut self, level: usize) -> Self {
        self.level = level;
        self
    }

    /// The one at `at` of `all`.
    #[must_use]
    pub fn placed(mut self, at: usize, all: usize) -> Self {
        self.place = Some((at, all));
        self
    }

    #[must_use]
    pub fn with_children(mut self, children: impl IntoIterator<Item = Self>) -> Self {
        self.children.extend(children);
        self
    }

    /// All of it as the text of a tooltip, for somebody who asks with the keyboard what this is.
    #[must_use]
    pub fn tip(&self) -> String {
        let mut text = self.name.clone();
        if !self.keys.is_empty() {
            text += &format!(" ({})", self.keys);
        }
        for more in [&self.value, &self.description] {
            if !more.is_empty() && *more != self.name {
                text += "\n";
                text += more;
            }
        }
        text
    }

    /// The keyboard is somewhere else.
    pub(crate) fn lose_focus(&mut self) {
        self.is_focused = false;
        self.children.iter_mut().for_each(Self::lose_focus);
    }

    /// It and all that is in it, each before what is in it.
    pub fn walk(&self) -> impl Iterator<Item = &Self> {
        let mut waiting = vec![self];
        std::iter::from_fn(move || {
            let node = waiting.pop()?;
            waiting.extend(node.children.iter().rev());
            Some(node)
        })
    }

    /// The first with this name, in it or itself.
    #[must_use]
    pub fn find(&self, role: Role, name: &str) -> Option<&Self> {
        self.walk().find(|node| node.role == role && node.name == name)
    }

    /// What can be used and has no name, so that nobody who doesn't see it knows what it is for. A test wants none of them.
    #[must_use]
    pub fn nameless(&self) -> Vec<&Self> {
        self.walk().filter(|node| node.role.is_for_use() && node.name.trim().is_empty()).collect()
    }
}
