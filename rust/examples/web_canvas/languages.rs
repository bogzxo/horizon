//! The first include starts at the content root. Each HUD then reads its
//! controls relative to its own directory, just as a larger game would.
use horizon::content::{ContentSource, Localization};

fn read(source: &dyn ContentSource, language: &str) -> Result<Localization, String> {
    let mut texts = Localization::new();
    texts.load_from_source(source, "canvas/lang", language)?;
    for key in ["title", "controls", "drop"] {
        if !texts.has(key) || texts.get(key).trim().is_empty() {
            return Err(format!("Missing {language} text for {key}"));
        }
    }
    Ok(texts)
}

#[cfg(target_arch = "wasm32")]
pub mod browser {
    use horizon::content::{FetchSource, Localization, PrimedSource};
    use horizon::desktop::PlatformStorage;
    use std::sync::mpsc::{self, Receiver, TryRecvError};

    #[derive(Default)]
    pub struct Languages {
        source: Option<PrimedSource>,
        pending: Option<Receiver<Result<(), String>>>,
        pub texts: Option<Localization>,
        pub notice: String,
    }

    fn preference() -> Result<std::path::PathBuf, String> {
        PlatformStorage::config("HorizonCanvas")
            .map(|p| p.join("language"))
            .map_err(|e| e.to_string())
    }

    impl Languages {
        pub fn start(&mut self, fetch: &FetchSource) {
            let (tx, rx) = mpsc::channel();
            self.pending = Some(rx);
            self.source = Some(fetch.source());
            self.notice = "Loading languages...".into();
            fetch.spawn_manifest("canvas/manifest.txt".into(), move |report| {
                let result =
                    report
                        .map_err(|e| e.to_string())
                        .and_then(|r| match r.failed.first() {
                            Some((path, e)) => Err(format!("{path}: {e}")),
                            None => Ok(()),
                        });
                let _ = tx.send(result);
            });
        }

        pub fn update(&mut self, switch: bool) {
            if let Some(rx) = &self.pending {
                let loaded = match rx.try_recv() {
                    Ok(result) => result,
                    Err(TryRecvError::Empty) => return,
                    Err(TryRecvError::Disconnected) => Err("Language fetch cancelled".into()),
                };
                self.pending = None;
                let saved = preference()
                    .ok()
                    .filter(|p| PlatformStorage::exists(p))
                    .and_then(|p| PlatformStorage::read_to_string(&p).ok());
                let lang = if saved.as_deref() == Some("fr") {
                    "fr"
                } else {
                    "en"
                };
                self.select(lang, false);
                if let Err(error) = loaded {
                    self.error(error);
                }
            } else if switch {
                let next = if self.texts.as_ref().is_some_and(|t| t.language() == "en") {
                    "fr"
                } else {
                    "en"
                };
                self.select(next, true);
            }
        }

        fn select(&mut self, lang: &str, save: bool) {
            let Some(source) = &self.source else { return };
            let texts = match super::read(source, lang) {
                Ok(texts) => texts,
                Err(e) => {
                    if self.texts.is_none() && lang == "fr" {
                        self.select("en", false);
                    }
                    self.error(e);
                    return;
                }
            };
            self.notice.clear();
            let mut storage = if PlatformStorage::current().capabilities().persistent {
                "persistent"
            } else {
                "session"
            };
            if save
                && let Err(e) = preference().and_then(|p| {
                    PlatformStorage::write_string(&p, lang).map_err(|e| e.to_string())
                })
            {
                self.notice = format!("Language not saved: {e}");
                storage = "failed";
            }
            if let Some(canvas) = canvas() {
                let _ = canvas.set_attribute("lang", lang);
                let _ = canvas.set_attribute("aria-label", &texts.get("title"));
                let _ = canvas.set_attribute("aria-description", &texts.get("controls"));
                let _ = canvas.set_attribute("data-language-storage", storage);
                let _ = canvas.remove_attribute("data-language-error");
            }
            self.texts = Some(texts);
        }

        fn error(&mut self, error: String) {
            // Include chains can span several files. Keep the HUD readable
            // and expose the full diagnostic to the browser inspector.
            self.notice = "Language unavailable. Check the language files.".into();
            if let Some(canvas) = canvas() {
                let _ = canvas.set_attribute("data-language-error", &error);
            }
        }
    }

    fn canvas() -> Option<web_sys::Element> {
        web_sys::window()?
            .document()?
            .get_element_by_id(super::super::CANVAS_ID)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use horizon::content::MemorySource;

    #[test]
    fn manifest_contains_both_relative_control_files_and_reports_a_missing_one() {
        macro_rules! asset {
            ($p:literal) => {
                ($p, &include_bytes!(concat!("../../web/", $p))[..])
            };
        }
        let files = [
            asset!("canvas/lang/en.hor"),
            asset!("canvas/lang/en/hud.hor"),
            asset!("canvas/lang/en/parts/controls.hor"),
            asset!("canvas/lang/fr.hor"),
            asset!("canvas/lang/fr/hud.hor"),
            asset!("canvas/lang/fr/parts/controls.hor"),
        ];
        let manifest = include_str!("../../web/canvas/manifest.txt");
        assert_eq!(manifest.lines().count(), files.len());
        for (path, _) in files {
            assert!(manifest.lines().any(|line| line == path));
        }
        let source = MemorySource::from_embedded(&files).unwrap();
        let en = read(&source, "en").unwrap();
        let fr = read(&source, "fr").unwrap();
        assert!(en.get("controls").contains("steer"));
        assert!(fr.get("controls").contains("diriger"));
        assert_ne!(fr.get("title"), en.get("title"));
        assert!(read(&source, "missing").is_err());
        let partial = MemorySource::from_embedded(&files[..5]).unwrap();
        assert!(read(&partial, "fr").is_err());
        assert!(read(&partial, "en").is_ok());
    }
}
