//! The window a settings page goes in: how big it is on a screen and the page set up the way a window wants it, with
//! a close of its own and an ask before everything is reset. Port of the sizing of `SettingsWindow` of Horizon.UI.
use super::page::SettingsPage;
use super::source::SettingsSource;
use glam::Vec2;
use horizon_core::Rect;

/// A settings page in a window of its own, sized for the screen it opens on.
pub struct SettingsWindow {
    page: SettingsPage,
    scale: f32,
}

impl SettingsWindow {
    /// What the window is on a screen with room for it.
    pub const WIDTH: f32 = 1040.0;
    pub const HEIGHT: f32 = 700.0;
    /// The most the window grows to at a scale of one, however big the screen.
    pub const MOST_WIDTH: f32 = 1500.0;
    pub const MOST_HEIGHT: f32 = 1000.0;
    /// How much of the screen the window takes.
    pub const SHARE_WIDTH: f32 = 0.72;
    pub const SHARE_HEIGHT: f32 = 0.78;
    /// A screen at least this big gets a window that takes `BIG_SHARE` of it, and a page zoomed to match.
    pub const BIG_WIDTH: f32 = 3200.0;
    pub const BIG_HEIGHT: f32 = 1800.0;
    pub const BIG_SHARE: f32 = 0.8;
    /// The screen a scale of one is drawn for.
    const BASE_WIDTH: f32 = 1920.0;
    const BASE_HEIGHT: f32 = 1080.0;

    /// A window over some sources, their parts in the order given.
    pub fn new(sources: Vec<Box<dyn SettingsSource>>, parts: &[&str]) -> Self {
        let mut page = SettingsPage::new();
        page.show_close = true;
        page.close_on_escape_with_search = true;
        page.ask_before_reset_all = true;
        for source in sources {
            page.add_source(source);
        }
        if !parts.is_empty() {
            page.order_parts(parts);
        }
        Self { page, scale: 1.0 }
    }

    /// A window round a page that is already made.
    pub fn with_page(mut page: SettingsPage) -> Self {
        page.show_close = true;
        page.close_on_escape_with_search = true;
        Self { page, scale: 1.0 }
    }

    pub fn page(&self) -> &SettingsPage {
        &self.page
    }
    pub fn page_mut(&mut self) -> &mut SettingsPage {
        &mut self.page
    }
    pub fn into_page(self) -> SettingsPage {
        self.page
    }

    /// How much bigger than a screen of 1920 by 1080 the screen is, never less than one, so a window opened on a big
    /// screen is read without leaning in.
    pub fn scale_in(room: Vec2) -> f32 {
        if room.x <= 0.0 || room.y <= 0.0 {
            return 1.0;
        }
        let scale = (room.x / Self::BASE_WIDTH).min(room.y / Self::BASE_HEIGHT);
        // In quarters, so the text isn't set at a size nothing else on the screen is
        ((scale * 4.0).round() / 4.0).clamp(1.0, 4.0)
    }

    /// How big the window is on a screen of this size: its share of the screen, kept between the least the page can
    /// be in and the most it grows to and never bigger than the screen.
    pub fn size_for(room: Vec2, least: Vec2, scale: f32) -> Vec2 {
        let scale = scale.max(1.0);
        if room.x <= 0.0 || room.y <= 0.0 {
            return Vec2::new(Self::WIDTH, Self::HEIGHT) * scale;
        }
        let big = room.x >= Self::BIG_WIDTH && room.y >= Self::BIG_HEIGHT;
        let share = if big {
            Vec2::splat(Self::BIG_SHARE)
        } else {
            Vec2::new(Self::SHARE_WIDTH, Self::SHARE_HEIGHT)
        };
        let most = if big {
            room
        } else {
            Vec2::new(Self::MOST_WIDTH, Self::MOST_HEIGHT) * scale
        };
        (room * share).max(least).min(most).min(room)
    }

    /// Where the window is on a screen: its size and in the middle. The page is zoomed to match the screen.
    pub fn place_in(&mut self, room: Vec2, least: Vec2) -> Rect {
        self.scale = Self::scale_in(room);
        self.page.set_zoom(self.scale);
        let size = Self::size_for(room, least, self.scale);
        Rect::from_center_size(room * 0.5, size)
    }

    /// The scale the window was last placed at.
    pub fn scale(&self) -> f32 {
        self.scale
    }

    /// The section a setting is written in, the name of the source it is read from and set in, `None` for one the
    /// window hasn't got. Not the group it is shown in: that's `SettingsPage::setting(key)`'s.
    pub fn section_of(&self, key: &str) -> Option<String> {
        self.page.source_section_of(key)
    }

    /// The window opened at a setting: its section unfolded, scrolled to and the keyboard on it. False for a key the
    /// window hasn't got.
    pub fn open_at(&mut self, key: &str) -> bool {
        self.page.reveal(key)
    }

    /// What every setting is now read again, after a file was changed somewhere else.
    pub fn refresh(&mut self) {
        self.page.refresh();
    }
}
