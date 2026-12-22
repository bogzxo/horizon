//! Clipboard picture codecs and the pluggable image backend.
//!
//! C# sources: `ClipboardPictureTests` and `Win32ClipboardTests` (device-independent bitmaps to and from
//! PNG, the v5 header the clipboard is written with) and `PlatformSharedTypesTests`
//! (`ClipboardPicture` refusing nothing-to-write). The system clipboard itself is not opened here:
//! `DesktopClipboard::new` opens it, so the backend contract is run against `InjectableImageClipboard`,
//! the backend the host swaps in for tests.

use horizon::desktop::{
    ClipboardError, ClipboardImageBackend, InjectableImageClipboard, PNG_SIGNATURE,
    PendingClipboardSlot, PlatformError, RgbaImageData, decode_dib_to_rgba, decode_png, dib_to_png,
    encode_dib_v5, encode_png_rgba, is_png, png_to_dib_v5,
};

// ---------------------------------------------------------------------------------------------------
// Device-independent bitmaps to RGBA (ClipboardPictureTests)
// ---------------------------------------------------------------------------------------------------

/// A 2 x 2 `BITMAPINFOHEADER` bitmap, the picture the C# tests build: red and green on the bottom row,
/// blue and white on the top. `alpha` is the fourth byte of each 32-bit pixel; a negative `height` is a
/// top-down bitmap, which stores the top row first.
fn bitmap(bits: u16, alpha: u8, top_down: bool) -> Vec<u8> {
    let height: i32 = if top_down { -2 } else { 2 };
    let mut dib = Vec::new();
    dib.extend_from_slice(&40u32.to_le_bytes()); // header size
    dib.extend_from_slice(&2i32.to_le_bytes()); // width
    dib.extend_from_slice(&height.to_le_bytes());
    dib.extend_from_slice(&1u16.to_le_bytes()); // planes
    dib.extend_from_slice(&bits.to_le_bytes());
    dib.extend_from_slice(&0u32.to_le_bytes()); // BI_RGB
    dib.extend_from_slice(&[0; 20]); // image size, resolution, colours used and important

    let blue = [255, 0, 0];
    let white = [255, 255, 255];
    let red = [0, 0, 255];
    let green = [0, 255, 0];
    let row = |left: [u8; 3], right: [u8; 3]| -> Vec<u8> {
        let mut bytes = Vec::new();
        for pixel in [left, right] {
            bytes.extend_from_slice(&pixel);
            if bits == 32 {
                bytes.push(alpha);
            }
        }
        // Rows are padded to four bytes: 2 x 3 bytes are 6, so two bytes of padding
        while bytes.len() % 4 != 0 {
            bytes.push(0);
        }
        bytes
    };
    let (top, bottom) = (row(blue, white), row(red, green));
    if top_down {
        dib.extend(top);
        dib.extend(bottom);
    } else {
        dib.extend(bottom);
        dib.extend(top);
    }
    dib
}

/// The same picture as RGBA, top row first.
fn picture_rgba(alpha: u8) -> Vec<u8> {
    vec![
        0, 0, 255, alpha, 255, 255, 255, alpha, // blue, white
        255, 0, 0, alpha, 0, 255, 0, alpha, // red, green
    ]
}

#[test]
fn a_24_bit_bitmap_is_turned_right_way_up_and_opaque() {
    let image = decode_dib_to_rgba(&bitmap(24, 0, false)).expect("decodes");
    assert_eq!((image.width, image.height), (2, 2));
    assert_eq!(image.rgba, picture_rgba(255));
}

#[test]
fn a_32_bit_bitmap_with_no_alpha_anywhere_is_read_as_opaque() {
    let image = decode_dib_to_rgba(&bitmap(32, 0, false)).expect("decodes");
    assert_eq!(image.rgba, picture_rgba(255));
}

#[test]
fn a_32_bit_bitmap_with_alpha_keeps_it() {
    let image = decode_dib_to_rgba(&bitmap(32, 128, false)).expect("decodes");
    assert_eq!(image.rgba, picture_rgba(128));
}

#[test]
fn a_top_down_bitmap_is_not_turned() {
    for (bits, alpha) in [(24, 0), (32, 200)] {
        let image = decode_dib_to_rgba(&bitmap(bits, alpha, true)).expect("decodes");
        let expected = picture_rgba(if bits == 32 { alpha } else { 255 });
        assert_eq!(image.rgba, expected, "{bits} bits");
    }
}

#[test]
fn a_bitmap_becomes_a_png_of_the_same_pixels() {
    let png = dib_to_png(&bitmap(32, 128, false)).expect("encodes");
    assert!(is_png(&png));
    let image = decode_png(&png).expect("decodes");
    assert_eq!((image.width, image.height), (2, 2));
    assert_eq!(image.rgba, picture_rgba(128));
}

#[test]
fn something_that_is_not_a_bitmap_is_refused() {
    assert!(matches!(
        decode_dib_to_rgba(&[1, 2, 3]),
        Err(ClipboardError::InvalidData(_))
    ));
    assert!(dib_to_png(&[1, 2, 3]).is_err());
    assert!(dib_to_png(&[]).is_err());
}

#[test]
fn a_bitmap_of_a_kind_the_clipboard_does_not_carry_is_refused() {
    // 8 bits a pixel needs a palette, and 16 bits a mask
    for bits in [1u16, 4, 8, 16] {
        let mut dib = bitmap(24, 0, false);
        dib[14..16].copy_from_slice(&bits.to_le_bytes());
        assert!(decode_dib_to_rgba(&dib).is_err(), "{bits} bits a pixel");
    }
    // Run-length coded
    let mut rle = bitmap(24, 0, false);
    rle[16..20].copy_from_slice(&1u32.to_le_bytes());
    assert!(decode_dib_to_rgba(&rle).is_err());
}

#[test]
fn a_bitmap_with_a_size_that_cannot_be_is_refused() {
    let cases: [(&str, i32, i32); 4] = [
        ("no width", 0, 2),
        ("negative width", -2, 2),
        ("no height", 2, 0),
        ("the one height with no positive twin", 2, i32::MIN),
    ];
    for (why, width, height) in cases {
        let mut dib = bitmap(24, 0, false);
        dib[4..8].copy_from_slice(&width.to_le_bytes());
        dib[8..12].copy_from_slice(&height.to_le_bytes());
        assert!(decode_dib_to_rgba(&dib).is_err(), "{why}");
    }
}

#[test]
fn a_bitmap_cut_short_is_refused_and_not_read_past() {
    let dib = bitmap(24, 0, false);
    for len in [40, 41, dib.len() - 1] {
        assert!(
            decode_dib_to_rgba(&dib[..len]).is_err(),
            "{len} of {} bytes",
            dib.len()
        );
    }
    // A header that claims more than there is
    let mut claims = dib.clone();
    claims[0..4].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(decode_dib_to_rgba(&claims).is_err());
}

// ---------------------------------------------------------------------------------------------------
// RGBA to the v5 bitmap (Win32ClipboardTests)
// ---------------------------------------------------------------------------------------------------

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().expect("four bytes"))
}

fn i32_at(bytes: &[u8], at: usize) -> i32 {
    i32::from_le_bytes(bytes[at..at + 4].try_into().expect("four bytes"))
}

#[test]
fn the_v5_bitmap_is_top_down_32_bit_with_straight_alpha_in_bgra_order() {
    let image = RgbaImageData::new(1, 2, vec![1, 2, 3, 0, 4, 5, 6, 127]).expect("valid");
    let dib = encode_dib_v5(&image).expect("encodes");

    assert_eq!(dib.len(), 124 + 8);
    assert_eq!(u32_at(&dib, 0), 124, "header size");
    assert_eq!(i32_at(&dib, 4), 1, "width");
    assert_eq!(
        i32_at(&dib, 8),
        -2,
        "a negative height is a top-down bitmap"
    );
    assert_eq!(u16::from_le_bytes([dib[12], dib[13]]), 1, "planes");
    assert_eq!(u16::from_le_bytes([dib[14], dib[15]]), 32, "bits a pixel");
    assert_eq!(u32_at(&dib, 16), 3, "BI_BITFIELDS");
    assert_eq!(u32_at(&dib, 20), 8, "size of the pixels");
    assert_eq!(u32_at(&dib, 40), 0x00FF_0000, "red mask");
    assert_eq!(u32_at(&dib, 44), 0x0000_FF00, "green mask");
    assert_eq!(u32_at(&dib, 48), 0x0000_00FF, "blue mask");
    assert_eq!(u32_at(&dib, 52), 0xFF00_0000, "alpha mask");
    assert_eq!(&dib[124..], [3, 2, 1, 0, 6, 5, 4, 127]);
}

#[test]
fn the_v5_bitmap_reads_back_as_the_picture_it_was_made_from() {
    let image = RgbaImageData::new(1, 2, vec![1, 2, 3, 0, 4, 5, 6, 127]).expect("valid");
    let back = decode_dib_to_rgba(&encode_dib_v5(&image).expect("encodes")).expect("decodes");
    assert_eq!(back, image);
}

#[test]
fn a_fully_transparent_pixel_keeps_its_colour_through_the_bitmap() {
    let image = RgbaImageData::new(1, 1, vec![12, 34, 56, 0]).expect("valid");
    let back = decode_dib_to_rgba(&image.encode_dib_v5().expect("encodes")).expect("decodes");
    assert_eq!(back.rgba, [12, 34, 56, 0]);
}

#[test]
fn a_v5_bitmap_with_the_one_height_that_cannot_be_turned_is_refused() {
    let image = RgbaImageData::new(1, 2, vec![1, 2, 3, 255, 4, 5, 6, 255]).expect("valid");
    let mut dib = encode_dib_v5(&image).expect("encodes");
    dib[8..12].copy_from_slice(&i32::MIN.to_le_bytes());
    assert!(decode_dib_to_rgba(&dib).is_err());
}

// ---------------------------------------------------------------------------------------------------
// Pictures that are not valid
// ---------------------------------------------------------------------------------------------------

#[test]
fn rgba_data_must_be_as_big_as_it_says() {
    assert!(RgbaImageData::new(1, 1, vec![0, 0, 0, 0]).is_ok());
    for (width, height, len) in [(1, 1, 3), (1, 1, 5), (0, 1, 0), (1, 0, 0), (2, 2, 12)] {
        assert!(
            matches!(
                RgbaImageData::new(width, height, vec![0; len]),
                Err(ClipboardError::InvalidData(_))
            ),
            "{width} x {height} with {len} bytes"
        );
    }
}

#[test]
fn a_picture_whose_size_overflows_is_refused_and_not_allocated() {
    assert!(RgbaImageData::new(u32::MAX, u32::MAX, Vec::new()).is_err());
    assert!(encode_png_rgba(u32::MAX, u32::MAX, &[]).is_err());
}

#[test]
fn invalid_image_data_is_not_encoded() {
    assert!(encode_png_rgba(1, 1, &[1, 2, 3]).is_err());
    assert!(encode_png_rgba(0, 1, &[]).is_err());
    assert!(encode_png_rgba(2, 1, &[0; 4]).is_err());
}

// ---------------------------------------------------------------------------------------------------
// PNG
// ---------------------------------------------------------------------------------------------------

#[test]
fn a_png_starts_with_the_png_signature_and_reads_back_as_it_was() {
    let rgba = vec![
        0, 0, 255, 255, 255, 255, 255, 128, //
        255, 0, 0, 0, 0, 255, 0, 255,
    ];
    let png = encode_png_rgba(2, 2, &rgba).expect("encodes");
    assert!(png.starts_with(&PNG_SIGNATURE));
    assert_eq!(PNG_SIGNATURE, [137, 80, 78, 71, 13, 10, 26, 10]);
    assert!(is_png(&png));

    let image = decode_png(&png).expect("decodes");
    assert_eq!((image.width, image.height), (2, 2));
    assert_eq!(image.rgba, rgba);
    assert_eq!(image.encode_png().expect("encodes again"), png);
}

#[test]
fn bytes_that_are_not_a_png_are_not_decoded() {
    assert!(!is_png(&[]));
    assert!(!is_png(&[1, 2, 3]));
    assert!(!is_png(&PNG_SIGNATURE[..7]));
    assert!(matches!(
        decode_png(&[1, 2, 3]),
        Err(ClipboardError::InvalidData(_))
    ));
    // The signature and nothing else is a png that is not a picture
    assert!(decode_png(&PNG_SIGNATURE).is_err());
}

#[test]
fn a_png_is_written_to_the_clipboard_with_a_bitmap_of_the_same_picture() {
    let image = RgbaImageData::new(1, 2, vec![1, 2, 3, 0, 4, 5, 6, 127]).expect("valid");
    let png = image.encode_png().expect("encodes");
    let (kept, dib) = png_to_dib_v5(&png).expect("converts");
    assert_eq!(kept, png, "the png goes on as it came");
    assert_eq!(decode_dib_to_rgba(&dib).expect("decodes"), image);
}

#[test]
fn something_that_is_not_a_png_is_not_written_to_the_clipboard() {
    assert!(png_to_dib_v5(&[1, 2, 3]).is_err());
    assert!(png_to_dib_v5(&[]).is_err());
}

// ---------------------------------------------------------------------------------------------------
// The image backend (PlatformSharedTypesTests.ClipboardPicture_Writer_and_Files_are_safe_when_missing_or_failing)
// ---------------------------------------------------------------------------------------------------

fn a_png() -> Vec<u8> {
    RgbaImageData::new(1, 1, vec![9, 8, 7, 255])
        .expect("valid")
        .encode_png()
        .expect("encodes")
}

#[test]
fn an_empty_clipboard_has_no_picture_to_read() {
    let clipboard = InjectableImageClipboard::new();
    assert!(matches!(
        clipboard.read_png(),
        Err(ClipboardError::ContentNotAvailable)
    ));
    assert_eq!(clipboard.current_png(), None);
}

#[test]
fn a_png_written_is_a_png_read() {
    let clipboard = InjectableImageClipboard::shared();
    let png = a_png();
    clipboard.write_png(&png).expect("writes");
    assert_eq!(clipboard.read_png().expect("reads"), png);
    assert_eq!(clipboard.current_png(), Some(png));
}

#[test]
fn nothing_and_not_a_png_are_not_written() {
    let clipboard = InjectableImageClipboard::new();
    let png = a_png();
    clipboard.write_png(&png).expect("writes");

    for refused in [&[][..], &[0x89, 0x50, 0x4E, 0x47][..], &[1u8, 2, 3][..]] {
        assert!(
            matches!(
                clipboard.write_png(refused),
                Err(ClipboardError::InvalidData(_))
            ),
            "{refused:?}"
        );
    }
    // What was there stays
    assert_eq!(clipboard.read_png().expect("reads"), png);
}

#[test]
fn a_read_that_was_set_up_to_fail_fails_once_and_then_the_clipboard_is_as_it_was() {
    let clipboard = InjectableImageClipboard::new();
    let png = a_png();
    clipboard.set_current_png(Some(png.clone()));
    clipboard.push_read_result(Err(ClipboardError::Occupied));
    clipboard.push_read_result(Ok(vec![1, 2, 3]));

    assert!(matches!(
        clipboard.read_png(),
        Err(ClipboardError::Occupied)
    ));
    assert_eq!(clipboard.read_png().expect("queued"), [1, 2, 3]);
    assert_eq!(clipboard.read_png().expect("then the picture"), png);

    clipboard.set_current_png(None);
    assert!(clipboard.read_png().is_err());
}

#[test]
fn the_backend_is_usable_through_the_trait_object_the_host_holds() {
    let backend: std::sync::Arc<dyn ClipboardImageBackend> = InjectableImageClipboard::shared();
    backend.write_png(&a_png()).expect("writes");
    assert!(is_png(&backend.read_png().expect("reads")));
}

#[test]
fn a_slot_is_finished_once_and_gives_its_result_once() {
    let slot: PendingClipboardSlot<Vec<u8>> = PendingClipboardSlot::new();
    assert!(!slot.is_finished());
    assert!(slot.take().is_none());

    let for_the_reader = slot.clone();
    slot.resolve(Ok(vec![1]));
    assert!(for_the_reader.is_finished());
    assert_eq!(for_the_reader.take().expect("finished").expect("ok"), [1]);
    assert!(!slot.is_finished());
    assert!(slot.take().is_none());

    let failed = PendingClipboardSlot::<String>::resolved(Err(ClipboardError::ContentNotAvailable));
    assert!(matches!(
        failed.take(),
        Some(Err(ClipboardError::ContentNotAvailable))
    ));
}

// ---------------------------------------------------------------------------------------------------
// Errors, as the platform layer reports them
// ---------------------------------------------------------------------------------------------------

#[test]
fn a_clipboard_error_reaches_the_platform_layer_as_what_it_is() {
    assert!(matches!(
        PlatformError::from(ClipboardError::InvalidData("bad".into())),
        PlatformError::Invalid { .. }
    ));
    let unsupported = PlatformError::from(ClipboardError::Unsupported("no html here"));
    assert!(unsupported.is_unsupported());
    for other in [
        ClipboardError::Occupied,
        ClipboardError::ContentNotAvailable,
        ClipboardError::Unavailable("closed".into()),
    ] {
        assert!(matches!(
            PlatformError::from(other),
            PlatformError::Backend { .. }
        ));
    }
}
