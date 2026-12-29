use super::sunrise::{Showing, Sunrise, paint_foot};
use crate::Frame;
use crate::core::Color;
#[cfg(feature = "assets")]
use crate::core::Rect;
#[cfg(feature = "assets")]
use glam::Vec2;

/// Where the screen's picture is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PictureStatus {
    /// Not looked for yet (nothing has drawn the screen).
    Unloaded,
    /// No picture is asked for, the colour is the whole screen.
    NoPicture,
    /// Waiting for the file (a browser still fetching it) or for an asset loader to read it with.
    Waiting,
    /// There is no such file. The screen goes without a picture.
    Missing,
    /// The file is there and could not be read or decoded. The screen goes without a picture.
    Failed(String),
    /// Drawn.
    Ready,
}

/// What the window shows while something has nothing else to show: the mark of Horizon, whose sun rises as far as the loading is,
/// with the name of the game, what is being done and a line for how much of it. It is up while a 3D scene waits for its first whole
/// frame, before the first scene, and while a load that [covers the screen](super::LoadPlan::cover_screen) goes.
///
/// A game can have an image of its own in place of the mark, another color, or no loading screen at all. Nothing in the license asks
/// for the mark.
///
/// It is drawn into the frame's screen-space canvas by [`LoadingService::draw`](super::LoadingService::draw),
/// over whatever the scenes drew, until the first scene has drawn
/// ([`LoadingService::scene_drawn`](super::LoadingService::scene_drawn)) or the load that covered it ends.
///
/// ```ignore
/// ctx.loading().configure_screen(|screen| {
///     screen.image = Some("assets/loading.png".into());
///     screen.color = Some(Color::rgb(0.02, 0.02, 0.03));
/// });
/// ```
#[derive(Debug, Clone)]
pub struct LoadingScreen {
    /// Whether there is one at all. Off, nothing is drawn, and a 3D scene that isn't whole yet stays behind the color that the window is
    /// cleared with.
    pub enabled: bool,
    /// The color of the window while it waits. Without one it is the dark ground of the mark.
    pub color: Option<Color>,
    /// The path of a PNG, JPEG or Aseprite file (its first frame) in place of the mark.
    pub image: Option<String>,
    /// How many pixels of the screen a pixel of the picture takes, 0 for as big as fits the window at
    /// its own shape. A picture bigger than the window is shrunk to fit whatever this says.
    pub image_scale: f32,
    /// Whether the picture is smoothed when it is drawn bigger or smaller than it is. Pixel art wants this off.
    pub smooth: bool,
    up: bool,
    mark: Sunrise,
    status: PictureStatus,
    loaded_for: Option<(Option<String>, bool)>,
    #[cfg(feature = "assets")]
    picture: Option<crate::graphics::Image>,
}

impl Default for LoadingScreen {
    fn default() -> Self {
        Self {
            enabled: true,
            color: None,
            image: None,
            image_scale: 0.0,
            smooth: true,
            up: false,
            mark: Sunrise::default(),
            status: PictureStatus::Unloaded,
            loaded_for: None,
            #[cfg(feature = "assets")]
            picture: None,
        }
    }
}

impl LoadingScreen {
    /// Whether it is up on its own, from [`LoadingScreen::show`] until the first scene has drawn.
    /// A covering load puts it up as well while it goes.
    pub fn is_up(&self) -> bool {
        self.up
    }

    /// Puts it up, as the window opens.
    pub fn show(&mut self) {
        self.up = true;
    }

    /// Takes it down.
    pub fn hide(&mut self) {
        self.up = false;
    }

    /// Where the picture is. Nothing is logged for a missing or unreadable one, this says.
    pub fn picture_status(&self) -> &PictureStatus {
        &self.status
    }

    /// Draws the screen over the whole of `frame`'s screen-space canvas. Returns whether it drew.
    pub(crate) fn draw(
        &mut self,
        frame: &mut Frame,
        showing: &Showing<'_>,
        #[cfg(feature = "assets")] assets: Option<&crate::assets2d::Assets2D>,
    ) -> bool {
        let viewport = frame.viewport;
        if !self.enabled || viewport.width < 1.0 || viewport.height < 1.0 {
            return false;
        }
        #[cfg(feature = "assets")]
        self.ensure_picture(assets);
        #[cfg(not(feature = "assets"))]
        {
            self.status = if self.image.as_deref().is_some_and(|p| !p.is_empty()) {
                PictureStatus::Waiting
            } else {
                PictureStatus::NoPicture
            };
        }
        if self.status == PictureStatus::NoPicture {
            self.mark.paint(&mut frame.ui_canvas, viewport, frame.scale_factor, self.color, showing);
            return true;
        }
        let scale = frame.scale_factor;
        frame.ui_canvas.with_opacity(showing.opacity, |canvas| self.paint_own(canvas, viewport, scale, showing));
        true
    }

    /// The game's own image, as soon as it is read.
    fn paint_own(&self, canvas: &mut crate::graphics::Canvas, viewport: crate::core::Rect, scale: f32, showing: &Showing<'_>) {
        canvas.fill_rect(viewport, self.color.unwrap_or(Color::rgb8(0x0d, 0x0b, 0x0b)).with_alpha(1.0));
        #[cfg(feature = "assets")]
        if let Some(picture) = &self.picture {
            let (size, source) = (viewport.size(), picture.size());
            if source.x >= 1.0 && source.y >= 1.0 {
                // At its own shape, as big as fits or as big as it was asked to be, never bigger than the window
                let fits = (size.x / source.x).min(size.y / source.y);
                let times = if self.image_scale > 0.0 {
                    self.image_scale.min(fits)
                } else {
                    fits
                };
                let drawn = source * times;
                // On whole device pixels, or pixel art comes out with rows of uneven height
                let device = if scale > 0.0 { scale } else { 1.0 };
                let corner = Vec2::new(
                    ((size.x - drawn.x) * 0.5 * device).floor() / device,
                    ((size.y - drawn.y) * 0.5 * device).floor() / device,
                );
                canvas.image(
                    picture,
                    Rect::from_min_size(viewport.min() + corner, drawn),
                    Color::WHITE,
                );
            }
        }

        #[cfg(not(feature = "assets"))]
        let _ = scale;
        if showing.is_up {
            paint_foot(canvas, viewport, showing);
        }
    }

    #[cfg(feature = "assets")]
    fn ensure_picture(&mut self, assets: Option<&crate::assets2d::Assets2D>) {
        let wanted = (self.image.clone(), self.smooth);
        if self.loaded_for.as_ref() != Some(&wanted) {
            self.loaded_for = Some(wanted);
            self.picture = None;
            self.status = PictureStatus::Unloaded;
        }
        if !matches!(
            self.status,
            PictureStatus::Unloaded | PictureStatus::Waiting
        ) {
            return;
        }
        let Some(path) = self.image.clone().filter(|p| !p.is_empty()) else {
            self.status = PictureStatus::NoPicture;
            return;
        };
        let Some(assets) = assets else {
            self.status = PictureStatus::Waiting;
            return;
        };
        use crate::content::LoadState as Content;
        match assets.store().load_state(&path) {
            Content::Pending => self.status = PictureStatus::Waiting,
            Content::Missing => self.status = PictureStatus::Missing,
            Content::Failed(message) => self.status = PictureStatus::Failed(message),
            Content::Loaded => match self.read_picture(assets, &path) {
                Ok(image) => {
                    self.picture = Some(image);
                    self.status = PictureStatus::Ready;
                }
                Err(message) => self.status = PictureStatus::Failed(message),
            },
        }
    }

    #[cfg(feature = "assets")]
    fn read_picture(
        &self,
        assets: &crate::assets2d::Assets2D,
        path: &str,
    ) -> Result<crate::graphics::Image, String> {
        use crate::graphics::{Filter, Image};
        let filter = if self.smooth {
            Filter::Linear
        } else {
            Filter::Nearest
        };
        let lower = path.to_ascii_lowercase();
        if lower.ends_with(".aseprite") || lower.ends_with(".ase") {
            // Its first frame, put together from its layers. Not through the strip cache: the strip of every frame
            // is what a sprite wants, the screen only ever wants one and lets it go
            let found = assets.store().find(path);
            let bytes = assets.read_limited(&found).map_err(|e| e.to_string())?;
            let document = crate::atlas::AsepriteFile::parse(bytes).map_err(|e| e.to_string())?;
            let frame = document.render_frame(0).map_err(|e| e.to_string())?;
            return Image::from_rgba(document.width(), document.height(), frame.pixels, filter)
                .map_err(|e| e.to_string());
        }
        assets.image(path, filter, None).map_err(|e| e.to_string())
    }
}
