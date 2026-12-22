use std::collections::BTreeSet;

use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::Font;
use horizon_input::{Event, InputEvent, Key, MouseButton, Phase, ScrollUnit};

#[cfg(not(target_arch = "wasm32"))]
pub use crate::dialogs::NativeFileSystem;
pub use crate::dialogs::{
    FileBrowseMode, FileChooser, FileEntry, FileEntryKind, FileFilter, FileKinds, FileOutcome,
    FilePlace, FileSystem, MemoryFileSystem,
};
use crate::display::{codicon_char, draw_codicon};
use crate::{Action, EventCtx, Paint, Widget};

/// Portable recent-path list (newest first), no startup filesystem I/O.
/// Persistence is explicit via `load_lines`/`to_lines` or caller-owned callbacks.
#[derive(Clone, Debug)]
pub struct UIRecentList {
    items: Vec<String>,
    max: usize,
}

impl Default for UIRecentList {
    fn default() -> Self {
        Self::new(5)
    }
}
impl UIRecentList {
    /// Host-owned preference storage, matching UIRecentList's recent binding.
    pub fn load_hidl(&mut self, source: &str) -> Result<(), horizon_hidl::DataError> {
        let values: Vec<String> = horizon_hidl::deserialize("recent", source)?;
        let mut items = crate::commands::RecentList::new(self.max);
        items.set_items(values);
        self.items = items.items().to_vec();
        Ok(())
    }
    pub fn to_hidl(&self) -> Result<String, horizon_hidl::DataError> {
        horizon_hidl::serialize("recent", &self.items, false)
    }

    #[must_use]
    pub fn new(max: usize) -> Self {
        Self {
            items: Vec::new(),
            max,
        }
    }

    #[must_use]
    pub fn items(&self) -> &[String] {
        &self.items
    }

    pub fn clear(&mut self) {
        self.items.clear();
    }

    pub fn remember(&mut self, path: impl Into<String>) {
        let path = path.into();
        if self.max == 0 || path.is_empty() {
            return;
        }
        if self.items.first().is_some_and(|p| p == &path) {
            return;
        }
        self.items.retain(|p| p != &path);
        self.items.insert(0, path);
        if self.max > 0 && self.items.len() > self.max {
            self.items.truncate(self.max);
        }
    }

    /// Loads from serialized lines (one path per line). Caller controls source.
    pub fn load_lines(&mut self, text: &str) {
        self.items.clear();
        if self.max == 0 {
            return;
        }
        for line in text.lines() {
            let p = line.trim_end_matches('\r');
            if p.is_empty() || self.items.iter().any(|x| x == p) {
                continue;
            }
            self.items.push(p.to_string());
            if self.max > 0 && self.items.len() >= self.max {
                break;
            }
        }
    }

    #[must_use]
    pub fn to_lines(&self) -> String {
        self.items.join("\n")
    }
}

/// File opener/save/folder contracts. UI is built by caller; callbacks keep writes user-controlled.
#[derive(Clone, Debug)]
pub struct FileDialogRequest {
    pub mode: FileBrowseMode,
    pub title: String,
    pub directory: String,
    pub name: String,
    pub filters: Vec<FileFilter>,
    pub allow_multiple: bool,
}

impl FileDialogRequest {
    #[must_use]
    pub fn open(title: impl Into<String>, directory: impl Into<String>) -> Self {
        Self {
            mode: FileBrowseMode::Open,
            title: title.into(),
            directory: directory.into(),
            name: String::new(),
            filters: Vec::new(),
            allow_multiple: false,
        }
    }

    #[must_use]
    pub fn save(
        title: impl Into<String>,
        directory: impl Into<String>,
        name: impl Into<String>,
    ) -> Self {
        Self {
            mode: FileBrowseMode::Save,
            title: title.into(),
            directory: directory.into(),
            name: name.into(),
            filters: Vec::new(),
            allow_multiple: false,
        }
    }

    #[must_use]
    pub fn folder(title: impl Into<String>, directory: impl Into<String>) -> Self {
        Self {
            mode: FileBrowseMode::Folder,
            title: title.into(),
            directory: directory.into(),
            name: String::new(),
            filters: Vec::new(),
            allow_multiple: false,
        }
    }

    #[must_use]
    pub fn with_filters(mut self, filters: Vec<FileFilter>) -> Self {
        self.filters = filters;
        self
    }

    #[must_use]
    pub fn with_multiple(mut self, allow_multiple: bool) -> Self {
        self.allow_multiple = allow_multiple;
        self
    }
}

/// High-level result for open/save/folder requests.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UIFileDialogOutcome {
    Cancelled,
    Picked(String),
    PickedMany(Vec<String>),
}

impl From<FileOutcome> for UIFileDialogOutcome {
    fn from(value: FileOutcome) -> Self {
        match value {
            FileOutcome::Cancelled => Self::Cancelled,
            FileOutcome::Picked(path) => Self::Picked(path),
        }
    }
}

#[derive(Clone, Debug, Default)]
struct MultiSelection {
    enabled: bool,
    selected: BTreeSet<String>,
    anchor: Option<usize>,
}

impl MultiSelection {
    fn clear(&mut self) {
        self.selected.clear();
        self.anchor = None;
    }
}
/// Higher-level browser wrapper around dialogs `FileChooser`.
/// Adds recent-list integration, side mouse-button history, and multi-select result collection.
pub struct UIFileBrowser {
    chooser: FileChooser,
    recent: UIRecentList,
    multi: MultiSelection,
}

impl UIFileBrowser {
    #[must_use]
    pub fn new(chooser: FileChooser, recent_max: usize) -> Self {
        Self {
            chooser,
            recent: UIRecentList::new(recent_max),
            multi: MultiSelection::default(),
        }
    }

    /// Builds a browser around an existing FileChooser (preferred; avoids guessing chooser constructors).
    #[must_use]
    pub fn from_chooser(chooser: FileChooser, allow_multiple: bool) -> Self {
        let mut this = Self::new(chooser, 12);
        this.multi.enabled = allow_multiple;
        this
    }

    #[must_use]
    pub fn in_memory(request: FileDialogRequest, fs: MemoryFileSystem) -> Self {
        let chooser = FileChooser::in_memory(
            request.mode,
            request.title,
            &request.directory,
            request.name,
            request.filters,
            fs,
        );
        let mut this = Self::new(chooser, 12);
        this.multi.enabled = request.allow_multiple;
        this
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[must_use]
    pub fn native(request: FileDialogRequest, roots: Vec<String>) -> Self {
        let chooser = FileChooser::native(
            request.mode,
            request.title,
            &request.directory,
            request.name,
            request.filters,
            roots,
        );
        let mut this = Self::new(chooser, 12);
        this.multi.enabled = request.allow_multiple;
        this
    }

    #[must_use]
    pub fn chooser(&self) -> &FileChooser {
        &self.chooser
    }

    pub fn chooser_mut(&mut self) -> &mut FileChooser {
        &mut self.chooser
    }

    #[must_use]
    pub fn recent(&self) -> &UIRecentList {
        &self.recent
    }

    pub fn recent_mut(&mut self) -> &mut UIRecentList {
        &mut self.recent
    }

    #[must_use]
    pub fn multi_select_enabled(&self) -> bool {
        self.multi.enabled
    }

    pub fn set_multi_select_enabled(&mut self, enabled: bool) {
        self.multi.enabled = enabled;
        if !enabled {
            self.multi.clear();
        }
    }

    #[must_use]
    pub fn selected_paths(&self) -> Vec<String> {
        self.multi.selected.iter().cloned().collect()
    }

    pub fn clear_multi_selection(&mut self) {
        self.multi.clear();
    }

    fn file_at(&self, index: usize) -> Option<&str> {
        let (kind, path, _, _) = self.chooser.entry_details(index)?;
        (kind == FileEntryKind::File).then_some(path)
    }
    /// Use the chooser's sorted, filtered row indices. Directories are navigation, never open-file results.
    pub fn select_file(&mut self, index: usize, extend: bool, toggle: bool) -> bool {
        if self.chooser.mode() != FileBrowseMode::Open || !self.multi.enabled {
            return false;
        }
        let Some(path) = self.file_at(index).map(str::to_owned) else {
            return false;
        };
        self.chooser.set_selected_index(Some(index));
        if !toggle {
            self.multi.selected.clear();
        }
        if extend {
            let anchor = *self.multi.anchor.get_or_insert(index);
            for i in anchor.min(index)..=anchor.max(index) {
                if let Some(file) = self.file_at(i).map(str::to_owned) {
                    self.multi.selected.insert(file);
                }
            }
        } else {
            self.multi.anchor = Some(index);
            if !self.multi.selected.insert(path.clone()) {
                self.multi.selected.remove(&path);
            }
        }
        true
    }
    pub fn take_outcome(&mut self) -> Option<UIFileDialogOutcome> {
        let outcome = self.chooser.take_outcome()?;
        let mut result = outcome.clone().into();
        if let FileOutcome::Picked(path) = outcome {
            if self.multi.enabled
                && self.chooser.mode() == FileBrowseMode::Open
                && self.multi.selected.contains(&path)
            {
                let items: Vec<String> = (0..self.chooser.entries().len())
                    .filter_map(|i| self.file_at(i))
                    .filter(|file| self.multi.selected.contains(*file))
                    .map(str::to_owned)
                    .collect();
                for file in items.iter().rev() {
                    self.recent.remember(file.clone());
                }
                if items.len() > 1 {
                    result = UIFileDialogOutcome::PickedMany(items);
                }
            }
            self.recent.remember(path);
        }
        self.multi.clear();
        Some(result)
    }
}

impl Widget for UIFileBrowser {
    fn scale_changed(&mut self, ui_scale: f32, display_scale: f32) {
        self.chooser.scale_changed(ui_scale, display_scale);
    }
    fn theme_changed(&mut self, theme: &crate::Theme) {
        self.chooser.theme_changed(theme);
    }
    fn wants_tab(&self) -> bool {
        self.chooser.wants_tab()
    }
    fn accepts_scroll(&self) -> bool {
        self.chooser.accepts_scroll()
    }
    fn accepts_text(&self) -> bool {
        self.chooser.accepts_text()
    }
    fn cursor(&self, bounds: Rect, point: Vec2) -> Option<crate::Cursor> {
        self.chooser.cursor(bounds, point)
    }

    fn measure(&self, font: &Font, available: Vec2) -> Vec2 {
        self.chooser.measure(font, available)
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        self.chooser.paint(ctx);
        // Multi-select overlay badge (non-invasive, no chooser code duplication).
        if self.multi.enabled && !self.multi.selected.is_empty() {
            let text = format!("{} selected", self.multi.selected.len());
            let pad = 6.0;
            let size = ctx.font.measure(&text, 12.0);
            let rect = Rect::new(
                ctx.bounds.right() - size.x - pad * 3.0,
                ctx.bounds.bottom() - 28.0,
                size.x + pad * 2.0,
                20.0,
            );
            ctx.canvas
                .rounded_rect(rect, 6.0, ctx.theme.accent.with_alpha(0.18));
            ctx.canvas.stroke_rect(rect, 6.0, 1.0, ctx.theme.accent);
            ctx.canvas.text(
                ctx.font,
                &text,
                Vec2::new(rect.x + pad, rect.y + 14.0),
                12.0,
                ctx.theme.text,
            );
        }
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        if !self.chooser.is_open() {
            return;
        }

        // Mouse side buttons for history (UIFileBrowser.Mouse.cs behavior).
        if let InputEvent::Pointer(p) = &event.event {
            if p.phase == Phase::Down && p.button == MouseButton::Button4 {
                if self.chooser.go_back() {
                    self.multi.clear();
                    ctx.redraw();
                    ctx.consume();
                    return;
                }
            }
            if p.phase == Phase::Down && p.button == MouseButton::Button5 {
                if self.chooser.go_forward() {
                    self.multi.clear();
                    ctx.redraw();
                    ctx.consume();
                    return;
                }
            }
        }

        if !self.multi.enabled || self.chooser.mode() != FileBrowseMode::Open {
            self.chooser.event(ctx, event);
            return;
        }
        let folder = self.chooser.folder().to_owned();
        let filter = self.chooser.filter_index();
        let before = self.chooser.selected_index();
        let pressed = match &event.event {
            InputEvent::Pointer(p) if p.phase == Phase::Down && p.button == MouseButton::Left => {
                self.chooser.entry_at_point(ctx.bounds, p.position)
            }
            _ => None,
        };
        self.chooser.event(ctx, event);
        if folder != self.chooser.folder() || filter != self.chooser.filter_index() {
            self.multi.clear();
        } else if self.chooser.is_open()
            && (before != self.chooser.selected_index()
                || pressed.is_some() && pressed == self.chooser.selected_index())
        {
            if let Some(index) = self.chooser.selected_index()
                && self.select_file(index, event.modifiers.shift, event.modifiers.primary())
            {
                ctx.redraw();
            } else {
                self.multi.clear();
            }
        }
    }

    fn focusable(&self) -> bool {
        self.chooser.focusable()
    }

    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        self.chooser.tick(ctx, dt);
    }
}

/// Virtualized file entry list with filtering and multi-selection.
/// Uses `FileKinds` for icon/kind metadata; caller supplies entries (portable data source).
pub struct FileListView {
    entries: Vec<FileEntry>,
    filtered: Vec<usize>,
    filter_query: String,
    selected: BTreeSet<usize>,
    anchor: Option<usize>,
    cursor: Option<usize>,
    scroll_y: f32,
    scroll_ease: crate::motion::SmoothScroll,
    row_h: f32,
    last_height: f32,
    show_hidden: bool,
}

impl Default for FileListView {
    fn default() -> Self {
        Self::new()
    }
}

impl FileListView {
    #[must_use]
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
            filtered: Vec::new(),
            filter_query: String::new(),
            selected: BTreeSet::new(),
            anchor: None,
            cursor: None,
            scroll_y: 0.0,
            scroll_ease: crate::motion::SmoothScroll::new(),
            row_h: 24.0,
            last_height: 0.0,
            show_hidden: true,
        }
    }

    pub fn set_entries(&mut self, entries: Vec<FileEntry>) {
        // Row indices are transient. Preserve identities when a directory refresh reorders rows.
        let selected: BTreeSet<_> = self
            .selected_entries()
            .iter()
            .map(|entry| entry.path.clone())
            .collect();
        let cursor = self.cursor_entry().map(|entry| entry.path.clone());
        let anchor = self
            .anchor
            .and_then(|i| self.entries.get(i))
            .map(|entry| entry.path.clone());
        self.entries = entries;
        self.selected = self
            .entries
            .iter()
            .enumerate()
            .filter_map(|(i, e)| selected.contains(&e.path).then_some(i))
            .collect();
        self.cursor = self
            .entries
            .iter()
            .position(|e| Some(&e.path) == cursor.as_ref());
        self.anchor = self
            .entries
            .iter()
            .position(|e| Some(&e.path) == anchor.as_ref());
        self.rebuild_filter();
    }

    #[must_use]
    pub fn entries(&self) -> &[FileEntry] {
        &self.entries
    }

    pub fn set_filter_query(&mut self, query: impl Into<String>) {
        self.filter_query = query.into();
        self.rebuild_filter();
    }

    #[must_use]
    pub fn filter_query(&self) -> &str {
        &self.filter_query
    }

    pub fn set_show_hidden(&mut self, show: bool) {
        self.show_hidden = show;
        self.rebuild_filter();
    }

    fn rebuild_filter(&mut self) {
        let q = self.filter_query.to_ascii_lowercase();
        self.filtered.clear();
        for (i, e) in self.entries.iter().enumerate() {
            if !self.show_hidden && e.name.starts_with('.') {
                continue;
            }
            if !q.is_empty() && !e.name.to_ascii_lowercase().contains(&q) {
                continue;
            }
            self.filtered.push(i);
        }
        self.selected.retain(|i| self.filtered.contains(i));
        if let Some(c) = self.cursor {
            if !self.filtered.contains(&c) {
                self.cursor = self.filtered.first().copied();
            }
        } else {
            self.cursor = self.filtered.first().copied();
        }
        self.anchor = self.anchor.filter(|i| self.filtered.contains(i));
        if self.last_height > 0.0 {
            self.reveal_cursor(self.last_height);
            self.clamp_scroll(self.last_height);
        } else {
            self.scroll_y = self.scroll_y.max(0.0);
        }
    }

    #[must_use]
    pub fn selected_entries(&self) -> Vec<&FileEntry> {
        self.selected
            .iter()
            .filter_map(|i| self.entries.get(*i))
            .collect()
    }

    #[must_use]
    pub fn cursor_entry(&self) -> Option<&FileEntry> {
        self.cursor.and_then(|i| self.entries.get(i))
    }

    fn visible_range(&self, height: f32) -> std::ops::Range<usize> {
        let total = self.filtered.len();
        if total == 0 || height <= 0.0 {
            return 0..0;
        }
        let first = ((self.scroll_y / self.row_h).floor() as usize).min(total);
        let last = (((self.scroll_y + height) / self.row_h).ceil() as usize + 1).min(total);
        first..last
    }

    fn row_at(&self, bounds: Rect, pos: Vec2) -> Option<usize> {
        if !bounds.contains(pos) {
            return None;
        }
        let local = pos.y - bounds.y + self.scroll_y;
        let idx = (local / self.row_h).floor() as isize;
        if idx < 0 {
            return None;
        }
        let idx = idx as usize;
        self.filtered.get(idx).copied()
    }

    fn set_cursor(&mut self, idx: usize, mods: horizon_input::Modifiers) {
        if mods.shift {
            if self.anchor.is_none() {
                self.anchor = self.cursor.or(Some(idx));
            }
            let anchor = self.anchor.unwrap_or(idx);
            let a = self.filtered.iter().position(|x| *x == anchor).unwrap_or(0);
            let b = self.filtered.iter().position(|x| *x == idx).unwrap_or(a);
            let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
            self.selected.clear();
            for i in &self.filtered[lo..=hi] {
                self.selected.insert(*i);
            }
        } else if mods.primary() {
            if !self.selected.insert(idx) {
                self.selected.remove(&idx);
            }
            self.anchor = Some(idx);
        } else {
            self.selected.clear();
            self.selected.insert(idx);
            self.anchor = Some(idx);
        }
        self.cursor = Some(idx);
    }

    fn entry_codicon(name: &str, kind: FileEntryKind) -> char {
        if kind == FileEntryKind::Directory {
            return codicon_char("folder").unwrap_or('\u{ea83}');
        }
        let lower = name.to_ascii_lowercase();
        let codicon = if lower.ends_with(".json") {
            "json"
        } else if lower.ends_with(".md") {
            "markdown"
        } else if lower.ends_with(".pdf") {
            "file-pdf"
        } else if lower.ends_with(".zip")
            || lower.ends_with(".tar")
            || lower.ends_with(".gz")
            || lower.ends_with(".7z")
            || lower.ends_with(".rar")
            || lower.ends_with(".xz")
        {
            "file-zip"
        } else {
            match FileKinds::icon_tag(name, kind) {
                "RS" | "CS" | "HOR" => "file-code",
                "CFG" => "settings",
                "DOC" => "file-text",
                "IMG" => "file-media",
                _ if !FileKinds::is_text(name) => "file-binary",
                _ => "file",
            }
        };
        codicon_char(codicon)
            .or_else(|| codicon_char("file"))
            .unwrap_or('\u{ea7b}')
    }

    fn clamp_scroll(&mut self, view_height: f32) {
        let max = (self.filtered.len() as f32 * self.row_h - view_height.max(0.0)).max(0.0);
        self.scroll_y = self.scroll_y.clamp(0.0, max);
    }

    fn reveal_cursor(&mut self, view_height: f32) {
        let Some(c) = self.cursor else {
            return;
        };
        let Some(pos) = self.filtered.iter().position(|x| *x == c) else {
            return;
        };
        let vh = view_height.max(0.0);
        let top = pos as f32 * self.row_h;
        let bottom = top + self.row_h;
        if top < self.scroll_y {
            self.scroll_y = top;
        } else if vh > 0.0 && bottom > self.scroll_y + vh {
            self.scroll_y = (bottom - vh).max(0.0);
        }
        self.clamp_scroll(vh);
    }

    fn emit_selection(&self, ctx: &mut EventCtx) {
        if let Some(c) = self.cursor {
            if let Some(pos) = self.filtered.iter().position(|x| *x == c) {
                ctx.emit(Action::Selected(pos));
            }
        }
        ctx.emit(Action::Changed);
    }

    fn move_cursor(&mut self, delta: isize, mods: horizon_input::Modifiers) {
        if self.filtered.is_empty() {
            return;
        }
        let next = match self
            .cursor
            .and_then(|c| self.filtered.iter().position(|x| *x == c))
        {
            Some(cur_pos) => {
                (cur_pos as isize + delta).clamp(0, self.filtered.len() as isize - 1) as usize
            }
            None => {
                if delta < 0 {
                    self.filtered.len() - 1
                } else {
                    0
                }
            }
        };
        let idx = self.filtered[next];
        self.set_cursor(idx, mods);
    }

    fn move_cursor_edge(&mut self, to_end: bool, mods: horizon_input::Modifiers) {
        let target = if to_end {
            self.filtered.last().copied()
        } else {
            self.filtered.first().copied()
        };
        if let Some(idx) = target {
            self.set_cursor(idx, mods);
        }
    }
}

impl Widget for FileListView {
    fn accepts_scroll_in(&self, bounds: Rect) -> bool {
        self.filtered.len() as f32 * self.row_h > bounds.height
    }

    fn can_autoscroll_at(&self, bounds: Rect, point: Vec2) -> (bool, bool) {
        (
            false,
            bounds.contains(point) && self.accepts_scroll_in(bounds),
        )
    }

    fn autoscroll_at(&mut self, bounds: Rect, _anchor: Vec2, delta_px: Vec2) -> bool {
        let before = self.scroll_y;
        self.scroll_y += delta_px.y;
        self.clamp_scroll(bounds.height);
        let max = (self.filtered.len() as f32 * self.row_h - bounds.height).max(0.0);
        self.scroll_ease.set_offset(self.scroll_y, max);
        before != self.scroll_y
    }

    fn measure(&self, _font: &Font, available: Vec2) -> Vec2 {
        Vec2::new(available.x.max(200.0), available.y.max(120.0))
    }

    fn focusable(&self) -> bool {
        true
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        let bounds = ctx.bounds;
        ctx.canvas.fill_rect(bounds, ctx.theme.surface);
        ctx.canvas.stroke_rect(bounds, 4.0, 1.0, ctx.theme.border);
        ctx.canvas.clipped(bounds, |canvas| {
            let range = self.visible_range(bounds.height);
            for row in range {
                let Some(entry_idx) = self.filtered.get(row).copied() else {
                    continue;
                };
                let Some(entry) = self.entries.get(entry_idx) else {
                    continue;
                };
                let y = bounds.y + row as f32 * self.row_h - self.scroll_y;
                let row_rect = Rect::new(bounds.x, y, bounds.width, self.row_h);
                if row_rect.bottom() < bounds.y || row_rect.y > bounds.bottom() {
                    continue;
                }
                let selected = self.selected.contains(&entry_idx);
                let cursor = self.cursor == Some(entry_idx);
                if selected {
                    canvas.fill_rect(row_rect, ctx.theme.selection);
                }
                if cursor && ctx.focused {
                    canvas.stroke_rect(
                        row_rect.inset(horizon_core::Insets::all(1.0)),
                        2.0,
                        1.0,
                        ctx.theme.accent,
                    );
                }
                let is_dir = matches!(entry.kind, FileEntryKind::Directory);
                let icon_ch = Self::entry_codicon(&entry.name, entry.kind);
                let icon_color = if is_dir {
                    ctx.theme.accent
                } else {
                    ctx.theme.muted
                };
                let icon_side = (self.row_h - 8.0).clamp(12.0, 18.0);
                let icon_rect = Rect::new(
                    row_rect.x + 8.0,
                    row_rect.y + (self.row_h - icon_side) * 0.5,
                    icon_side,
                    icon_side,
                );
                draw_codicon(canvas, icon_ch, icon_rect, icon_color, ctx.scale);
                canvas.text(
                    ctx.font,
                    &entry.name,
                    Vec2::new(
                        row_rect.x + 14.0 + icon_side,
                        row_rect.y + self.row_h * 0.72,
                    ),
                    13.0,
                    ctx.theme.text,
                );
                if !is_dir {
                    let size = FileKinds::format_size(entry.size);
                    let w = ctx.font.measure(&size, 11.0).x;
                    canvas.text(
                        ctx.font,
                        &size,
                        Vec2::new(row_rect.right() - 10.0 - w, row_rect.y + self.row_h * 0.72),
                        11.0,
                        ctx.theme.muted,
                    );
                }
            }
        });
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        self.last_height = ctx.bounds.height;
        let page_rows = (ctx.bounds.height / self.row_h.max(1.0)).floor().max(1.0) as isize;
        match &event.event {
            InputEvent::Scroll(scroll) => {
                let max = (self.filtered.len() as f32 * self.row_h - ctx.bounds.height).max(0.0);
                if matches!(scroll.unit, ScrollUnit::Lines) {
                    if (self.scroll_ease.offset() - self.scroll_y).abs() > 1.0 {
                        self.scroll_ease.set_offset(self.scroll_y, max);
                    }
                    self.scroll_ease
                        .wheel(-scroll.delta.y * self.row_h * 3.0, max);
                    ctx.request_smooth();
                } else {
                    self.scroll_y -= scroll.pixels(ctx.bounds.size()).y;
                    self.clamp_scroll(ctx.bounds.height);
                    self.scroll_ease.set_offset(self.scroll_y, max);
                }
                ctx.redraw();
                ctx.consume();
            }
            InputEvent::Pointer(p) if p.phase == Phase::Down && p.button == MouseButton::Left => {
                if let Some(idx) = self.row_at(ctx.bounds, p.position) {
                    self.set_cursor(idx, event.modifiers);
                    self.reveal_cursor(ctx.bounds.height);
                    self.emit_selection(ctx);
                    ctx.focus();
                    ctx.redraw();
                    ctx.consume();
                }
            }
            InputEvent::Key {
                key, down: true, ..
            } => match key {
                Key::Up => {
                    self.move_cursor(-1, event.modifiers);
                    self.reveal_cursor(ctx.bounds.height);
                    self.emit_selection(ctx);
                    ctx.redraw();
                    ctx.consume();
                }
                Key::Down => {
                    self.move_cursor(1, event.modifiers);
                    self.reveal_cursor(ctx.bounds.height);
                    self.emit_selection(ctx);
                    ctx.redraw();
                    ctx.consume();
                }
                Key::Home => {
                    self.move_cursor_edge(false, event.modifiers);
                    self.reveal_cursor(ctx.bounds.height);
                    self.emit_selection(ctx);
                    ctx.redraw();
                    ctx.consume();
                }
                Key::End => {
                    self.move_cursor_edge(true, event.modifiers);
                    self.reveal_cursor(ctx.bounds.height);
                    self.emit_selection(ctx);
                    ctx.redraw();
                    ctx.consume();
                }
                Key::PageUp => {
                    self.move_cursor(-page_rows, event.modifiers);
                    self.reveal_cursor(ctx.bounds.height);
                    self.emit_selection(ctx);
                    ctx.redraw();
                    ctx.consume();
                }
                Key::PageDown => {
                    self.move_cursor(page_rows, event.modifiers);
                    self.reveal_cursor(ctx.bounds.height);
                    self.emit_selection(ctx);
                    ctx.redraw();
                    ctx.consume();
                }
                Key::Enter => {
                    if let Some(entry) = self.cursor_entry() {
                        ctx.emit(Action::Submitted(entry.path.clone()));
                        ctx.consume();
                    }
                }
                Key::A if event.modifiers.primary() => {
                    self.selected.clear();
                    for i in &self.filtered {
                        self.selected.insert(*i);
                    }
                    self.emit_selection(ctx);
                    ctx.redraw();
                    ctx.consume();
                }
                _ => {}
            },
            _ => {}
        }
    }

    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        if self.scroll_ease.is_active() {
            let max = (self.filtered.len() as f32 * self.row_h - ctx.bounds.height).max(0.0);
            let active = self.scroll_ease.tick(dt, max);
            self.scroll_y = self.scroll_ease.painted_offset();
            if active {
                ctx.redraw();
            }
            if self.scroll_ease.is_active() {
                ctx.request_smooth();
            }
        }
    }
}

/// Convenience constructors mirroring C# UIFileDialogs surface.
pub struct UIFileDialogs;

impl UIFileDialogs {
    #[must_use]
    pub fn open(
        title: impl Into<String>,
        directory: impl Into<String>,
        filters: Vec<FileFilter>,
    ) -> FileDialogRequest {
        FileDialogRequest::open(title, directory).with_filters(filters)
    }

    #[must_use]
    pub fn save(
        title: impl Into<String>,
        directory: impl Into<String>,
        name: impl Into<String>,
        filters: Vec<FileFilter>,
    ) -> FileDialogRequest {
        FileDialogRequest::save(title, directory, name).with_filters(filters)
    }

    #[must_use]
    pub fn folder(title: impl Into<String>, directory: impl Into<String>) -> FileDialogRequest {
        FileDialogRequest::folder(title, directory)
    }
}
