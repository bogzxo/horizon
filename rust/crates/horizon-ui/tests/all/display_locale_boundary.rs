use horizon_content::{localization::Localization, memory::MemorySource};
use horizon_core::Rect;
use horizon_ui::{
    Ui,
    display::{Badge, Chip, Notice, Readout},
    theme::Tone,
};

#[test]
fn notice_label_follows_active_language_and_preserves_literal_display_values() {
    let source = MemorySource::from_embedded(&[
        (
            "locales/en.hor",
            br#"let strings = { status: "OK" };"#.as_slice(),
        ),
        (
            "locales/fr.hor",
            br#"let strings = { status: "Operation terminee avec succes" };"#.as_slice(),
        ),
    ])
    .unwrap();
    let mut lang = Localization::new();
    lang.load(&source, "locales", "en").unwrap();
    let en = lang.snapshot();
    let mut ui = Ui::new();
    ui.set_locale(Some(en.clone()));
    let message = ui.add(Notice::new("@status", Tone::Info));
    let expected = ui.add(Notice::new("OK", Tone::Info));
    // The C# icon prefix comes before the message, so this label does not start with @.
    let prefixed = ui.add(Notice::new("@status", Tone::Info).with_icon("info"));
    let escaped = ui.add(Notice::new("@@status", Tone::Info));
    let readout = ui.add(Readout::new("@status", "@status"));
    let badge = ui.add(Badge::new("@status"));
    let chip = ui.add(Chip::new("@status"));
    let measure = |ui: &mut Ui| {
        ui.update(&Default::default(), Rect::new(0., 0., 1200., 800.), 0.016);
        [message, expected, prefixed, escaped, readout, badge, chip]
            .map(|id| ui.bounds(id).unwrap().width)
    };
    let first = measure(&mut ui);
    assert_eq!(first[0], first[1]);
    assert!(first[3] > first[0]);
    lang.load(&source, "locales", "fr").unwrap();
    ui.set_locale(Some(lang.snapshot()));
    let translated = measure(&mut ui);
    assert!(translated[0] > first[0]);
    assert_eq!(&translated[1..], &first[1..]);
    ui.set_strings(Some(en));
    assert_eq!(measure(&mut ui), first);
    ui.set_strings(None);
    assert_eq!(measure(&mut ui), translated);
    assert_eq!(ui.get::<Notice>(message).unwrap().text, "@status");
    assert_eq!(ui.get::<Readout>(readout).unwrap().value, "@status");
}

#[test]
fn translated_notice_wraps_inside_a_fixed_padded_width_with_automatic_height() {
    use horizon_core::Insets;
    use horizon_layout::Style;

    let source = MemorySource::from_embedded(&[
        ("locales/en.hor", br#"let strings = { status: "OK" };"#.as_slice()),
        ("locales/fr.hor", br#"let strings = { status: "Votre paiement a ete recu et votre compte a ete mis a jour" };"#.as_slice()),
    ]).unwrap();
    let mut lang = Localization::new();
    let mut ui = Ui::new();
    let padded = ui.add(Notice::new("@status", Tone::Info));
    let reference = ui.add(Notice::new("@status", Tone::Info));
    let mut style = Style::default();
    style.size.x = 100.;
    ui.set_style(reference, style);
    style.size.x = 180.;
    style.padding = Insets::new(40., 5., 40., 7.);
    style.margin = Insets::all(4.);
    ui.set_style(padded, style);
    // Arrange measures children a second time. It must offer the same 100px
    // content width used to compute the group's automatic height.
    let group = ui.add(horizon_ui::containers::Group);
    ui.set_style(group, style);
    let child = ui.add_child(group, Notice::new("@status", Tone::Info));
    let mut measure = |language: &str| {
        lang.load(&source, "locales", language).unwrap();
        ui.set_locale(Some(lang.snapshot()));
        ui.update(&Default::default(), Rect::new(0., 0., 800., 600.), 0.016);
        let bounds = ui.bounds(padded).unwrap();
        let inner = ui.bounds(reference).unwrap();
        assert_eq!(bounds.width, 180.);
        assert_eq!(inner.width, 100.);
        assert!((bounds.height - inner.height - 12.).abs() < 0.001);
        let nested = ui.bounds(child).unwrap();
        assert!((nested.height - inner.height).abs() < 0.001);
        assert!((ui.bounds(group).unwrap().height - bounds.height).abs() < 0.001);
        bounds.height
    };
    let compact = measure("en");
    assert!(measure("fr") > compact);
    assert_eq!(measure("en"), compact);
}
