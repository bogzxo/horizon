//! What a reader that must not borrow the loaded language holds instead: a [`LocaleSnapshot`] and the
//! generation that says when to take another. Used by whatever measures and paints `@key` texts.

use std::sync::Arc;

use horizon_content::{ContentStore, LocaleSnapshot, Localization, MemorySource};

fn store() -> ContentStore {
    ContentStore::new(Arc::new(
        MemorySource::from_entries([
            (
                "l/en-gb.hor",
                r#"let strings = { hi: "Hello", menu: { quit: "Quit", welcome: "Hello {name}, ready?" }, at: "@mail" };"#,
            ),
            (
                "l/fr-fr.hor",
                r#"let strings = { hi: "Bonjour", menu: { quit: "Quitter" } };"#,
            ),
            ("l/broken.hor", "let strings = ;"),
        ])
        .unwrap(),
    ))
}

fn loaded(language: &str) -> Localization {
    let mut loc = Localization::new();
    loc.load(&*store().source(), "l", language).unwrap();
    loc
}

#[test]
fn a_snapshot_and_the_localization_are_safe_to_share_between_threads() {
    fn shareable<T: Clone + Send + Sync + 'static>() {}
    shareable::<LocaleSnapshot>();
    let snapshot = loaded("en-gb").snapshot();
    let read = std::thread::spawn(move || snapshot.get("hi"))
        .join()
        .unwrap();
    assert_eq!(read, "Hello");
}

#[test]
fn nothing_loaded_is_generation_zero_and_an_empty_snapshot() {
    let loc = Localization::new();
    assert_eq!(loc.generation(), 0);
    let snapshot = loc.snapshot();
    assert_eq!(snapshot.generation(), 0);
    assert!(snapshot.is_empty());
    assert_eq!(
        (snapshot.language(), snapshot.folder(), snapshot.count()),
        ("", "", 0)
    );
    // with no texts every key is its own text
    assert_eq!(snapshot.get("menu.quit"), "menu.quit");
    assert_eq!(snapshot.resolve_text("@menu.quit"), "@menu.quit");
}

#[test]
fn generation_goes_up_for_a_load_that_worked_and_stays_for_one_that_did_not() {
    let store = store();
    let source = store.source();
    let mut loc = Localization::new();
    loc.load(&*source, "l", "en-gb").unwrap();
    assert_eq!(loc.generation(), 1);
    // a language that is not there, one that does not run, and a folder that is not there
    assert!(loc.load(&*source, "l", "de-de").is_err());
    assert!(loc.load(&*source, "l", "broken").is_err());
    assert!(loc.load(&*source, "nowhere", "en-gb").is_err());
    assert_eq!(
        loc.generation(),
        1,
        "a failed load leaves the texts and the generation"
    );
    assert_eq!(loc.language(), "en-gb");
    loc.load(&*source, "l", "en-gb").unwrap();
    assert_eq!(
        loc.generation(),
        2,
        "the same language loaded again is another load"
    );
    loc.load(&*source, "l", "fr-fr").unwrap();
    assert_eq!(loc.generation(), 3);
}

#[test]
fn a_snapshot_keeps_the_texts_it_was_taken_with() {
    let store = store();
    let source = store.source();
    let mut loc = Localization::new();
    loc.load(&*source, "l", "en-gb").unwrap();
    let english = loc.snapshot();
    loc.load(&*source, "l", "fr-fr").unwrap();
    let french = loc.snapshot();

    assert_eq!((english.language(), english.generation()), ("en-gb", 1));
    assert_eq!(english.get("hi"), "Hello");
    assert_eq!(english.resolve_text("@menu.quit"), "Quit");
    assert!(english.has("menu.welcome"));
    assert_eq!(english.count(), 4);
    assert_eq!(english.folder(), "l");

    assert_eq!((french.language(), french.generation()), ("fr-fr", 2));
    assert_eq!(french.resolve_text("@menu.quit"), "Quitter");
    assert!(!french.has("menu.welcome"));
    assert_eq!(french.keys().collect::<Vec<_>>(), ["hi", "menu.quit"]);
    assert!(!english.same_source(&french));

    // a failed load changes neither the texts nor what a snapshot taken afterwards says
    assert!(loc.load(&*source, "l", "broken").is_err());
    assert!(loc.snapshot().same_source(&french));
    assert_eq!(loc.snapshot().generation(), french.generation());
}

#[test]
fn a_clone_of_a_snapshot_or_of_the_localization_is_the_same_loaded_language() {
    let loc = loaded("en-gb");
    let (a, b) = (loc.snapshot(), loc.snapshot());
    assert!(a.same_source(&b));
    assert!(a.clone().same_source(&b));
    let copy = loc.clone();
    assert!(copy.snapshot().same_source(&a));
    assert_eq!(copy.generation(), loc.generation());

    // the copy loading another language is its own, and the original does not follow
    let mut copy = copy;
    copy.load(&*store().source(), "l", "fr-fr").unwrap();
    assert_eq!(loc.get("hi"), "Hello");
    assert_eq!(copy.get("hi"), "Bonjour");
    assert!(!copy.snapshot().same_source(&a));
}

#[test]
fn two_catalogs_loaded_apart_can_share_a_generation_and_are_not_the_same_source() {
    let one = loaded("en-gb");
    let other = loaded("en-gb");
    assert_eq!(one.generation(), other.generation());
    assert_eq!(one.snapshot().get("hi"), other.snapshot().get("hi"));
    assert!(!one.snapshot().same_source(&other.snapshot()));
    // an empty one is no more the same as another empty one
    assert!(
        !Localization::new()
            .snapshot()
            .same_source(&Localization::new().snapshot())
    );
}

#[test]
fn replacing_the_whole_resource_gives_snapshots_from_before_nothing_of_the_new_one() {
    let mut resource = loaded("en-gb");
    let before = resource.snapshot();
    resource = Localization::new();
    assert_eq!(resource.generation(), 0);
    assert!(!resource.snapshot().same_source(&before));
    // the reader that kept its snapshot still reads the language it had, and can tell the generation went back
    assert_eq!(before.get("hi"), "Hello");
    assert_ne!(before.generation(), resource.generation());
}

#[test]
fn a_text_is_resolved_without_making_a_string() {
    let loc = loaded("en-gb");
    let snapshot = loc.snapshot();

    // the text by its key is borrowed from the texts, so asking again gives the very same bytes
    let first = snapshot.resolve_text("@menu.quit");
    let again = snapshot.resolve_text("@menu.quit");
    assert_eq!(first, "Quit");
    assert!(std::ptr::eq(first, again));
    assert!(std::ptr::eq(first, loc.resolve_text("@menu.quit")));

    // anything else is the very text that was given
    for plain in ["Quit", "", "@", "@menu.nothing", "no key"] {
        assert!(
            std::ptr::eq(snapshot.resolve_text(plain), plain),
            "{plain:?}"
        );
        assert!(std::ptr::eq(loc.resolve_text(plain), plain), "{plain:?}");
    }
    assert!(matches!(
        snapshot.resolve_cow("@hi"),
        std::borrow::Cow::Borrowed("Hello")
    ));
    assert!(matches!(
        loc.resolve_cow("@hi"),
        std::borrow::Cow::Borrowed("Hello")
    ));
    assert_eq!(snapshot.resolve("@hi"), "Hello");
}

#[test]
fn empty_and_escaped_texts_resolve_as_c_sharp_resolves_them() {
    let snapshot = loaded("en-gb").snapshot();
    assert_eq!(snapshot.resolve_text(""), "");
    assert_eq!(snapshot.resolve_text("@"), "@", "a lone mark is the text");
    // two marks are one written on purpose, and what follows is not looked up
    assert_eq!(snapshot.resolve_text("@@"), "@");
    assert_eq!(snapshot.resolve_text("@@hi"), "@hi");
    assert_eq!(snapshot.resolve_text("@@@hi"), "@@hi");
    // a text that is itself a key's text is not resolved again
    assert_eq!(snapshot.resolve_text("@at"), "@mail");
    assert_eq!(snapshot.resolve_text("a@hi"), "a@hi");
    assert!(
        Localization::is_key("@hi") && !Localization::is_key("@@hi") && !Localization::is_key("@")
    );
}

#[test]
fn a_snapshot_formats_and_answers_like_the_localization_it_came_from() {
    let loc = loaded("en-gb");
    let snapshot = loc.snapshot();
    let name: &dyn std::fmt::Display = &"Ryu";
    assert_eq!(
        snapshot.format("menu.welcome", &[("name", name)]),
        "Hello Ryu, ready?"
    );
    assert_eq!(
        snapshot.format("menu.welcome", &[("name", name)]),
        loc.format("menu.welcome", &[("name", name)])
    );
    assert_eq!(snapshot.format("menu.welcome", &[]), "Hello {name}, ready?");
    assert_eq!(
        snapshot.format("menu.welcome", &[("other", name)]),
        "Hello {name}, ready?"
    );
    assert_eq!(
        snapshot.format("menu.missing", &[("name", name)]),
        "menu.missing"
    );
    assert_eq!(snapshot.keys().count(), loc.keys().count());
}

#[test]
fn repeated_lookups_of_a_big_language_cost_no_copy_of_it() {
    // 20,000 texts: taking a snapshot a frame and resolving a text a frame must not depend on how many
    let mut text = String::from("let strings = {\n");
    for i in 0..20_000 {
        text.push_str(&format!("    k{i}: \"text {i}\",\n"));
    }
    text.push_str("};");
    let source = MemorySource::from_entries([("big/en-gb.hor", text)]).unwrap();
    let mut loc = Localization::new();
    loc.load(&source, "big", "en-gb").unwrap();
    let taken = loc.snapshot();
    for _ in 0..10_000 {
        let snapshot = loc.snapshot();
        assert!(snapshot.same_source(&taken));
        assert_eq!(snapshot.resolve_text("@k19999"), "text 19999");
        assert_eq!(snapshot.generation(), loc.generation());
    }
    assert_eq!(loc.count(), 20_000);
}
