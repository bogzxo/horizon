//! Loading Aseprite files and sprite sheets out of a [`ContentSource`].
//!
//! Everything the loaders reach for (included `.hor` files, inherited sheets, the images and
//! `.aseprite` files a sheet names, the external tileset file an Aseprite tilemap links to)
//! is read through the source, never from the host file system. That keeps packed content,
//! overlays, in-memory sources and the browser's fetch source working the same way.

use horizon_content::{ContentSource, ReadAll as _};

use crate::{
    AsepriteFile, AtlasBuilder, Error, GridAnimationManager, GridSpriteSheet, PagedSpriteSheet,
    SpriteSheet, SpriteSheetDefinition, load_grid_sheet,
};

/// Reads `path` from `source`. The source's own spelling of the path is tried first (it may
/// name where a relative or aliased path really lives), then the path as written.
fn read_bytes(source: &dyn ContentSource, path: &str) -> Result<Vec<u8>, String> {
    let resolved = source.resolve_path(path);
    match source.read_bytes(&resolved) {
        Ok(bytes) => Ok(bytes),
        Err(first) if resolved == path => Err(first.to_string()),
        Err(first) => source
            .read_bytes(path)
            .map_err(|second| format!("{first}; {second}")),
    }
}

impl AsepriteFile {
    /// Opens an `.aseprite` file from `source`. Relative paths of its file-linked tilesets
    /// resolve against `path`, see [`Self::render_frames_from_source`].
    pub fn open_from_source(source: &dyn ContentSource, path: &str) -> Result<Self, Error> {
        Self::open_with_resolver(path, |p| read_bytes(source, p))
    }

    /// Renders every frame, reading file-linked tilesets from `source`. Each external file is
    /// parsed once however many frames and cels use it.
    pub fn render_frames_from_source(
        &self,
        source: &dyn ContentSource,
    ) -> Result<Vec<crate::RgbaImage>, Error> {
        self.render_frames_with_resolver(|p| read_bytes(source, p))
    }
}

impl SpriteSheetDefinition {
    /// Opens a `.hor` sprite sheet (or a bare `.aseprite` file) from `source`, with its
    /// includes, inherited sheets and layer themes read from `source` too.
    pub fn open_from_source(source: &dyn ContentSource, path: &str) -> Result<Self, Error> {
        Self::open_with_bytes(path, |p| read_bytes(source, p))
    }
}

impl SpriteSheet {
    /// Builds a sprite sheet from an Aseprite file read out of `source`, including its
    /// file-linked tilesets.
    pub fn from_aseprite_source(
        name: impl Into<String>,
        ase: &AsepriteFile,
        builder: AtlasBuilder,
        source: &dyn ContentSource,
    ) -> Result<Self, Error> {
        Self::from_aseprite_with_resolver(name, ase, builder, |p| read_bytes(source, p))
    }

    /// Packs a sheet definition, reading its images and Aseprite files from `source`.
    pub fn from_definition_source(
        def: &SpriteSheetDefinition,
        builder: AtlasBuilder,
        source: &dyn ContentSource,
    ) -> Result<Self, Error> {
        Self::from_definition_with_bytes(def, builder, |p| read_bytes(source, p))
    }
}

impl PagedSpriteSheet {
    /// Builds a paged sprite sheet from an Aseprite file read out of `source`, including its
    /// file-linked tilesets.
    pub fn from_aseprite_source(
        name: impl Into<String>,
        ase: &AsepriteFile,
        builder: AtlasBuilder,
        source: &dyn ContentSource,
    ) -> Result<Self, Error> {
        Self::from_aseprite_with_resolver(name, ase, builder, |p| read_bytes(source, p))
    }

    /// Packs a sheet definition into pages, reading its images and Aseprite files from `source`.
    pub fn from_definition_source(
        def: &SpriteSheetDefinition,
        builder: AtlasBuilder,
        source: &dyn ContentSource,
    ) -> Result<Self, Error> {
        Self::from_definition_with_bytes(def, builder, |p| read_bytes(source, p))
    }
}

impl GridSpriteSheet {
    /// `SpriteSheet.LoadSpriteSheetFromDirectory` over a content source: the folder `dir` of
    /// `source` holds `def_file` (`definition.hor` is the usual name) and the picture it names.
    /// The fuzz of the animations comes from `seed` when there is one.
    pub fn load_directory_from_source(
        source: &dyn ContentSource,
        dir: &str,
        def_file: &str,
        seed: Option<u64>,
    ) -> Result<(Self, GridAnimationManager), Error> {
        if !source.dir_exists(dir) {
            return Err(Error::Io(format!(
                "Failed to find directory '{dir}' to load sprite!"
            )));
        }
        load_grid_sheet(dir, def_file, seed, |p| read_bytes(source, p))
    }
}
