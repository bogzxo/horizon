use crate::Frame;
use crate::core::{Color, Rect};
use glam::Vec2;

/// The picture the engine brings, for a game that has none of its own.
pub const DEFAULT_IMAGE: &str = "Assets/global/loading.aseprite";

/// How far the load the screen covers is, for the bar.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScreenProgress {
    /// 0 to 1, what has really finished.
    pub fraction: f32,
    /// The running stage cannot say how far it is: the bar shows a marker moving along the track instead
    /// of a fill.
    pub indeterminate: bool,
}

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

/// What the window shows while something has nothing else to show: a colour with a picture over it,
/// the engine's own unless the game brings one, and a bar for the real progress of the load it
/// covers. Port of C# `LoadingScreen`, which is the boot screen only, so here it is also what a
/// load that [covers the screen](super::LoadPlan::cover_screen) puts up.
///
/// It is drawn into the frame's screen-space canvas by [`LoadingService::draw`](super::LoadingService::draw),
/// over whatever the scenes drew, until the first scene has drawn
/// ([`LoadingService::scene_drawn`](super::LoadingService::scene_drawn)) or the load that covered it ends.
///
/// ```ignore
/// ctx.loading().configure_screen(|screen| {
///     screen.image = Some("Assets/loading.png".into());
///     screen.color = Color::rgb(0.02, 0.02, 0.03);
/// });
/// ```
#[derive(Debug, Clone)]
pub struct LoadingScreen {
    /// Whether there is one at all. Off, nothing is drawn.
    pub enabled: bool,
    /// The colour of the window while it waits, wherever the picture is not or is see-through. The
    /// night blue of the engine's own picture unless told otherwise.
    pub color: Color,
    /// The path of a PNG, JPEG or Aseprite file (its first frame), `None` for the colour alone.
    pub image: Option<String>,
    /// How many pixels of the screen a pixel of the picture takes, 0 for as big as fits the window at
    /// its own shape. A picture bigger than the window is shrunk to fit whatever this says.
    pub image_scale: f32,
    /// Whether the picture is smoothed when it is drawn bigger or smaller than it is. Pixel art wants this off.
    pub smooth: bool,
    /// Whether a load that has a fraction gets a bar.
    pub show_progress: bool,
    up: bool,
    status: PictureStatus,
    loaded_for: Option<(Option<String>, bool)>,
    #[cfg(feature = "assets")]
    picture: Option<crate::graphics::Image>,
}

impl Default for LoadingScreen {
    fn default() -> Self {
        Self {
            enabled: true,
            color: Color::rgb(0.05, 0.08, 0.13),
            image: Some(DEFAULT_IMAGE.to_owned()),
            image_scale: 0.0,
            smooth: true,
            show_progress: true,
            up: false,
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

    /// Draws the screen over the whole viewport of `frame`'s screen-space canvas. Returns whether it drew.
    pub(crate) fn draw(
        &mut self,
        frame: &mut Frame,
        progress: Option<ScreenProgress>,
        #[cfg(feature = "assets")] assets: Option<&crate::assets2d::Assets2D>,
    ) -> bool {
        let viewport = frame.viewport;
        let size = viewport.size();
        if !self.enabled || size.x < 1.0 || size.y < 1.0 {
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

        let canvas = &mut frame.ui_canvas;
        canvas.fill_rect(
            viewport,
            Color {
                a: 1.0,
                ..self.color
            },
        );

        #[cfg(feature = "assets")]
        if let Some(picture) = &self.picture {
            let source = picture.size();
            if source.x >= 1.0 && source.y >= 1.0 {
                // At its own shape, as big as fits or as big as it was asked to be, never bigger than the window
                let fits = (size.x / source.x).min(size.y / source.y);
                let scale = if self.image_scale > 0.0 {
                    self.image_scale.min(fits)
                } else {
                    fits
                };
                let drawn = source * scale;
                // On whole device pixels, or pixel art comes out with rows of uneven height
                let device = if frame.scale_factor > 0.0 {
                    frame.scale_factor
                } else {
                    1.0
                };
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

        if let (true, Some(progress)) = (self.show_progress, progress) {
            draw_bar(canvas, viewport, progress, frame.time);
        }
        true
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

/// What the words under the bar are written with.
#[cfg(feature = "nanite")]
#[derive(Default)]
pub(crate) struct BarFont(pub crate::graphics::Font);

/// Says under the bar of [`draw_bar`] what is waited for.
#[cfg(feature = "nanite")]
pub(crate) fn draw_words(canvas: &mut crate::graphics::Canvas, viewport: Rect, font: &crate::graphics::Font, text: &str) {
    const SIZE: f32 = 13.0;
    let size = viewport.size();
    let width = font.measure(text, SIZE).x;
    let top = viewport.bottom() - (size.y * 0.1).max(36.0) + 10.0;
    let at = Vec2::new((viewport.left() + (size.x - width) * 0.5).max(viewport.left()).round(), top.round());
    canvas.text(font, text, at, SIZE, Color::rgba(1.0, 1.0, 1.0, 0.7));
}

pub(crate) fn draw_bar(
    canvas: &mut crate::graphics::Canvas,
    viewport: Rect,
    progress: ScreenProgress,
    time: f64,
) {
    let size = viewport.size();
    let width = (size.x * 0.4).clamp(80.0, 360.0).min(size.x);
    let height = 4.0;
    let left = viewport.left() + (size.x - width) * 0.5;
    let top = viewport.bottom() - (size.y * 0.1).max(36.0) - height;
    let track = Rect::new(left, top, width, height);
    canvas.rounded_rect(track, height * 0.5, Color::rgba(1.0, 1.0, 1.0, 0.15));
    let fill = if progress.indeterminate {
        // Not a measure of anything: a marker that says it is going, over the part that is known
        let known = progress.fraction.clamp(0.0, 1.0);
        if known > 0.0 {
            canvas.rounded_rect(
                Rect::new(left, top, width * known, height),
                height * 0.5,
                Color::rgba(1.0, 1.0, 1.0, 0.45),
            );
        }
        let marker = width * 0.2;
        let at = ((time * 0.9).fract() as f32) * (width + marker) - marker;
        let from = at.max(0.0);
        let to = (at + marker).min(width);
        (to > from).then(|| Rect::new(left + from, top, to - from, height))
    } else {
        let known = progress.fraction.clamp(0.0, 1.0);
        (known > 0.0).then(|| Rect::new(left, top, width * known, height))
    };
    if let Some(fill) = fill {
        canvas.rounded_rect(fill, height * 0.5, Color::rgba(1.0, 1.0, 1.0, 0.85));
    }
}
