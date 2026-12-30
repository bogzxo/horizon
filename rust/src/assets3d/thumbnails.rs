//! Thumbnails of the models of a project, for an editor or a file chooser. One thread looks for those that are there from an earlier
//! time, and another one makes the rest from the files as they are, those on show first. Neither waits for a renderer or for a model
//! that is cooked.

use std::collections::HashSet;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};

use horizon_graphics::Image;

mod drawn;
mod store;
mod surface;

pub use drawn::{GREY, ThumbnailScene, shown, shrink};
pub use store::ThumbnailStore;

/// A larger file isn't read for its thumbnail alone.
const LARGEST: u64 = 32 << 20;
/// How many the second thread has at a time, so that it needn't wait for the next frame after each one.
const AHEAD: usize = 3;

/// What there is to show of a model.
#[derive(Clone, Debug)]
pub enum ModelThumbnail {
    /// What it looks like, and what is said of it, such as its triangles.
    Drawn(Image, String),
    /// Something is said of it, and it has no thumbnail.
    Says(String),
    /// It can't be shown, and why.
    Broken(String),
}

/// The size of a model that is too large to be read for its thumbnail, such as 40 MB. A `.gltf` has its triangles in a file beside it.
pub fn too_large(file: &Path) -> Option<String> {
    let size = |file: &Path| std::fs::metadata(file).map_or(0, |about| about.len());
    let beside = file
        .extension()
        .is_some_and(|end| end.eq_ignore_ascii_case("gltf"));
    let size = size(file)
        + if beside {
            size(&file.with_extension("bin"))
        } else {
            0
        };
    (size > LARGEST).then(|| format!("{} MB", size >> 20))
}

/// A number of triangles in a few letters, for example 1.24 M triangles.
pub fn triangles(count: u64) -> String {
    let short = match count as f64 {
        n if n >= 1e6 => format!("{:.2} M", n / 1e6),
        n if n >= 1e3 => format!("{:.1} K", n / 1e3),
        _ => count.to_string(),
    };
    format!("{short} triangle{}", if count == 1 { "" } else { "s" })
}

/// What is known about a file from an earlier time, `None` if its thumbnail has to be made.
fn known(side: u32, store: &ThumbnailStore, file: &Path) -> Option<ModelThumbnail> {
    let kept = store.get(file).filter(|(image, _)| image.width() == side);
    let kept = kept.map(|(image, says)| ModelThumbnail::Drawn(image, says));
    kept.or_else(|| too_large(file).map(ModelThumbnail::Says))
}

fn made(side: u32, store: &ThumbnailStore, root: &Path, file: &Path) -> ModelThumbnail {
    let name = file
        .strip_prefix(root)
        .unwrap_or(file)
        .to_string_lossy()
        .replace('\\', "/");
    let (scene, sources) = match ThumbnailScene::of_file(side, root, &name) {
        Ok(read) => read,
        Err(why) => return ModelThumbnail::Broken(why),
    };
    let says = triangles(scene.triangle_count() as u64);
    let Some(image) = scene.draw() else {
        return ModelThumbnail::Says(says);
    };
    store.keep(file, sources, &says, &image);
    ModelThumbnail::Drawn(image, says)
}

/// A thread that answers for one file after the other, from the first question on. It ends with this.
struct Worker<T> {
    questions: Option<Sender<PathBuf>>,
    answers: (Sender<(PathBuf, T)>, Receiver<(PathBuf, T)>),
    /// How many of them are still to come.
    left: usize,
}

impl<T: Send + 'static> Worker<T> {
    fn new() -> Self {
        Self {
            questions: None,
            answers: channel(),
            left: 0,
        }
    }

    fn ask<W: Fn(&Path) -> T + Send + 'static>(
        &mut self,
        name: &str,
        file: PathBuf,
        work: impl FnOnce() -> W,
    ) {
        let questions = match self.questions.take() {
            Some(questions) => questions,
            None => {
                let (send, files) = channel::<PathBuf>();
                let (answers, work) = (self.answers.0.clone(), work());
                let run = move || {
                    files
                        .into_iter()
                        .try_for_each(|file| answers.send((file.clone(), work(&file))).ok())
                };
                if std::thread::Builder::new()
                    .name(name.into())
                    .spawn(run)
                    .is_err()
                {
                    return;
                }
                send
            }
        };
        self.left += usize::from(questions.send(file).is_ok());
        self.questions = Some(questions);
    }

    fn next(&mut self) -> Option<(PathBuf, T)> {
        let answer = self.answers.1.try_recv().ok()?;
        self.left -= 1;
        Some(answer)
    }
}

/// The thumbnails of the models of one project. [`Self::show`] is asked in every frame for those that are on show.
pub struct ModelThumbnails {
    root: PathBuf,
    side: u32,
    store: ThumbnailStore,
    /// The files that were asked for since the project was opened.
    asked: HashSet<PathBuf>,
    /// Those of them whose thumbnails have to be made, and those that have one.
    bare: Vec<PathBuf>,
    drawn: HashSet<PathBuf>,
    looks: Worker<Option<ModelThumbnail>>,
    makes: Worker<ModelThumbnail>,
}

impl ModelThumbnails {
    /// `side` is how many pixels a thumbnail has along each side.
    pub fn new(root: &Path, side: u32, store: ThumbnailStore) -> Self {
        let (looks, makes) = (Worker::new(), Worker::new());
        Self {
            root: root.to_owned(),
            side,
            store,
            asked: HashSet::new(),
            bare: Vec::new(),
            drawn: HashSet::new(),
            looks,
            makes,
        }
    }

    fn look_for(&mut self, file: PathBuf) {
        let (side, store) = (self.side, &self.store);
        self.looks.ask("cached thumbnails", file, || {
            let store = store.clone();
            move |file: &Path| known(side, &store, file)
        });
    }

    /// Goes on with the thumbnails, those of `wanted` first and in this order, and tells what is new. Whether more is on its way.
    pub fn show(&mut self, wanted: &[PathBuf], news: &mut Vec<(PathBuf, ModelThumbnail)>) -> bool {
        for file in wanted {
            if !self.asked.contains(file) {
                self.asked.insert(file.clone());
                self.look_for(file.clone());
            }
        }
        while let Some((file, known)) = self.looks.next() {
            match known {
                // It was looked at again, and is the same.
                Some(ModelThumbnail::Drawn(..)) if self.drawn.contains(&file) => {}
                Some(about) => {
                    self.drawn.insert(file.clone());
                    news.push((file, about));
                }
                None if self.bare.contains(&file) => {}
                None => self.bare.push(file),
            }
        }
        while let Some((file, about)) = self.makes.next() {
            self.drawn.insert(file.clone());
            news.push((file, about));
        }
        // What stands before others among those that are known already is made before them too.
        while self.makes.left < AHEAD && !(self.bare.is_empty() || self.looks.left > 0) {
            let next = wanted
                .iter()
                .find_map(|file| self.bare.iter().position(|bare| bare == file))
                .unwrap_or(0);
            let file = self.bare.remove(next);
            let (side, root, store) = (self.side, &self.root, &self.store);
            self.makes.ask("model thumbnails", file, || {
                let (root, store) = (root.clone(), store.clone());
                move |file: &Path| {
                    // A damaged file must not take the thread with it.
                    let made = catch_unwind(AssertUnwindSafe(|| made(side, &store, &root, file)));
                    made.unwrap_or_else(|_| ModelThumbnail::Broken("rendering failed".into()))
                }
            });
        }
        self.looks.left + self.makes.left > 0
    }

    /// These files of the project are others now, or any of them if there are none. The models that were asked for are looked at again
    /// when one of the files can belong to a model, and those that it does belong to are drawn again.
    pub fn look_again(&mut self, files: &[PathBuf]) {
        let of_a_model = |file: &PathBuf| match file.extension() {
            Some(end) => ["glb", "gltf", "bin", "obj", "mtl", "png", "jpg", "jpeg"]
                .iter()
                .any(|own| end.eq_ignore_ascii_case(own)),
            // It can be a folder.
            None => true,
        };
        if files.is_empty() || files.iter().any(of_a_model) {
            for file in self.asked.clone() {
                self.look_for(file);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    /// A folder for one test, which goes with it.
    pub(super) struct Folder(PathBuf);

    impl Folder {
        pub(super) fn new(name: &str) -> Self {
            let folder = std::env::temp_dir()
                .join(format!("horizon-thumbnails-{name}-{}", std::process::id()));
            _ = std::fs::remove_dir_all(&folder);
            std::fs::create_dir_all(&folder).unwrap();
            Self(folder)
        }

        pub(super) fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            _ = std::fs::remove_dir_all(&self.0);
        }
    }

    const LEAF: &str = "v 0 0 0\nv 1 0 0\nv 0 2 0\nf 1 2 3\n";

    fn all(thumbs: &mut ModelThumbnails, wanted: &[PathBuf]) -> Vec<(PathBuf, ModelThumbnail)> {
        let (mut news, started) = (Vec::new(), Instant::now());
        while thumbs.show(wanted, &mut news) {
            assert!(started.elapsed().as_secs() < 20, "{news:?}");
            std::thread::sleep(Duration::from_millis(2));
        }
        news
    }

    #[test]
    fn those_on_show_come_first_and_all_are_there_the_next_time() {
        let folder = Folder::new("models");
        let root = folder.path().join("project");
        std::fs::create_dir_all(&root).unwrap();
        let store = ThumbnailStore::new(Some(folder.path().join("kept")));
        let files: Vec<_> = (0..8)
            .map(|number| root.join(format!("{number}.obj")))
            .collect();
        for file in &files {
            std::fs::write(file, LEAF).unwrap();
        }
        let broken = root.join("broken.gltf");
        std::fs::write(&broken, "nothing").unwrap();
        // One that takes long is left until a scene has it.
        let large = root.join("large.glb");
        std::fs::File::create(&large)
            .unwrap()
            .set_len(40 << 20)
            .unwrap();

        let mut thumbs = ModelThumbnails::new(&root, 64, store.clone());
        let mut wanted = [files.as_slice(), &[broken.clone(), large.clone()]].concat();
        wanted[..8].reverse();
        let news = all(&mut thumbs, &wanted);
        let drawn: Vec<_> = news
            .iter()
            .filter(|(_, about)| matches!(about, ModelThumbnail::Drawn(..)))
            .map(|(file, _)| file)
            .collect();
        assert_eq!(drawn, wanted[..8].iter().collect::<Vec<_>>());
        let of = |file: &Path| {
            news.iter()
                .find(|(of, _)| of == file)
                .map(|(_, about)| about.clone())
        };
        assert!(
            matches!(of(&files[0]), Some(ModelThumbnail::Drawn(_, says)) if says == "1 triangle"),
            "{news:?}"
        );
        assert!(
            matches!(of(&broken), Some(ModelThumbnail::Broken(why)) if why.contains("broken.gltf")),
            "{news:?}"
        );
        assert!(
            matches!(of(&large), Some(ModelThumbnail::Says(says)) if says == "40 MB"),
            "{news:?}"
        );
        assert!(
            all(&mut thumbs, &wanted).is_empty(),
            "nothing is made twice"
        );

        // The program starts again. Only the thread that looks has something to do.
        let mut thumbs = ModelThumbnails::new(&root, 64, store);
        let news = all(&mut thumbs, &files);
        assert_eq!(news.len(), 8);
        assert!(thumbs.makes.questions.is_none(), "one was made again");

        std::fs::write(&files[3], format!("{LEAF}v 3 0 0\nf 1 2 4\n")).unwrap();
        thumbs.look_again(&[root.join("Play.hidl")]);
        assert!(
            all(&mut thumbs, &[]).is_empty(),
            "a script belongs to no model"
        );
        thumbs.look_again(&files[3..4]);
        let news = all(&mut thumbs, &[]);
        let [(file, ModelThumbnail::Drawn(_, says))] = &*news else {
            panic!("{news:?}")
        };
        assert_eq!((file, &**says), (&files[3], "2 triangles"));
    }
}
