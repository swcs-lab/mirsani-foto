use super::*;
use crate::image::icc;

fn fixture_path(name: &str) -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join(name)
}

#[test]
fn icc_linear_profile_converts_rgba_png_and_tiff() {
    let png_untagged = decode_bytes(PNG_LINEAR_UNTAGGED).expect("decode untagged PNG");
    let png_tagged = decode_bytes(PNG_LINEAR_ICC).expect("decode tagged PNG");
    assert_linear_icc_rgba_conversion(&png_untagged, &png_tagged);

    let tiff_untagged = decode_bytes(TIFF_LINEAR_UNTAGGED).expect("decode untagged TIFF");
    let tiff_tagged = decode_bytes(TIFF_LINEAR_ICC).expect("decode tagged TIFF");
    assert_linear_icc_rgba_conversion(&tiff_untagged, &tiff_tagged);

    let webp_untagged = decode_bytes(WEBP_LINEAR_UNTAGGED).expect("decode untagged WebP");
    let webp_tagged = decode_bytes(WEBP_LINEAR_ICC).expect("decode tagged WebP");
    assert_linear_icc_rgba_conversion(&webp_untagged, &webp_tagged);
}

#[test]
fn icc_gray_profile_converts_gray_png() {
    let untagged = decode_bytes(PNG_GRAY_ICC_UNTAGGED).expect("decode untagged gray PNG");
    let tagged = decode_bytes(PNG_GRAY_ICC).expect("decode tagged gray PNG");
    assert_eq!((tagged.width, tagged.height), (2, 1));
    assert_pixel_eq(&untagged, 0, 0, [128, 128, 128, 255]);
    assert_pixel_eq(&untagged, 1, 0, [64, 64, 64, 255]);

    let first = pixel(&tagged, 0, 0);
    let second = pixel(&tagged, 1, 0);
    assert_eq!(first[3], 255);
    assert_eq!(second[3], 255);
    assert_eq!(first[0], first[1]);
    assert_eq!(first[1], first[2]);
    assert!(
        first[0] > 165 && first[0] < 210,
        "gray 128 should brighten to ~188, got {first:?}"
    );
    assert!(second[0] > 64 + 30, "gray 64 should brighten, got {second:?}");
    assert_eq!(second[0], second[1]);
    assert_eq!(second[1], second[2]);
}

#[test]
fn icc_linear_profile_converts_jpeg_and_multichunk_profile() {
    let untagged = decode_bytes(JPEG_LINEAR_UNTAGGED).expect("decode untagged JPEG");
    let tagged = decode_bytes(JPEG_LINEAR_ICC).expect("decode tagged JPEG");
    let multichunk = decode_bytes(JPEG_ICC_MULTICHUNK).expect("decode multi-chunk ICC JPEG");
    assert_eq!((tagged.width, tagged.height), (4, 4));
    assert_eq!((multichunk.width, multichunk.height), (4, 4));
    // Two-chunk APP2 profile assembles to the same result as one chunk.
    assert_eq!(tagged.data, multichunk.data);

    // (0,0) mid gray 128 -> ~188 in sRGB.
    let gray_untagged = pixel(&untagged, 0, 0);
    let gray_tagged = pixel(&tagged, 0, 0);
    assert_pixel_near(&untagged, 0, 0, bgra(128, 128, 128), 14);
    assert_eq!(gray_tagged[3], 255);
    assert!(
        gray_tagged[0] > gray_untagged[0] + 30,
        "JPEG linear gray must brighten: untagged {gray_untagged:?}, tagged {gray_tagged:?}"
    );
    assert!(gray_tagged[0] > 165 && gray_tagged[0] < 212, "{gray_tagged:?}");

    // (1,0) saturated red stays red.
    assert_pixel_near(&tagged, 1, 0, bgra(255, 0, 0), 18);
    let red_untagged = pixel(&untagged, 1, 0);
    let red_tagged = pixel(&tagged, 1, 0);
    assert!((i32::from(red_tagged[2]) - i32::from(red_untagged[2])).abs() <= 12);
}

#[test]
fn invalid_or_srgb_icc_profiles_fall_back_to_raw_pixels() {
    let png_untagged = decode_bytes(PNG_LINEAR_UNTAGGED).expect("decode untagged PNG");
    let png_invalid = decode_bytes(PNG_INVALID_ICC).expect("decode invalid ICC PNG");
    assert_eq!(png_invalid.data, png_untagged.data);

    let tiff_untagged = decode_bytes(TIFF_LINEAR_UNTAGGED).expect("decode untagged TIFF");
    let tiff_invalid = decode_bytes(TIFF_INVALID_ICC).expect("decode invalid ICC TIFF");
    assert_eq!(tiff_invalid.data, tiff_untagged.data);

    let jpeg_untagged = decode_bytes(JPEG_LINEAR_UNTAGGED).expect("decode untagged JPEG");
    let jpeg_invalid = decode_bytes(JPEG_INVALID_ICC).expect("decode invalid ICC JPEG");
    assert_eq!(jpeg_invalid.data, jpeg_untagged.data);

    // Embedded standard sRGB profile equals untagged decode (skipped, not double-converted).
    let png_srgb = decode_bytes(PNG_SRGB_ICC).expect("decode sRGB ICC PNG");
    assert_eq!(png_srgb.data, png_untagged.data);

    // Truncated/random and CMYK/unsupported profiles leave straight pixels untouched.
    let mut truncated = icc::StraightPixels::Rgb(vec![128, 128, 128]);
    truncated.apply_icc(Some(&LINEAR_ICC[..48])).expect("truncated fallback");
    match truncated {
        icc::StraightPixels::Rgb(values) => assert_eq!(values, vec![128, 128, 128]),
        _ => panic!("truncated ICC must not change pixel layout"),
    }

    let mut garbage = icc::StraightPixels::Rgba(vec![1, 2, 3, 4]);
    garbage.apply_icc(Some(b"not an icc profile")).expect("garbage fallback");
    match garbage {
        icc::StraightPixels::Rgba(values) => assert_eq!(values, vec![1, 2, 3, 4]),
        _ => panic!("garbage ICC must not change pixel layout"),
    }

    let mut cmyk = LINEAR_ICC.to_vec();
    cmyk[16..20].copy_from_slice(b"CMYK");
    let mut cmyk_pixels = icc::StraightPixels::Rgb(vec![10, 20, 30]);
    cmyk_pixels.apply_icc(Some(&cmyk)).expect("CMYK profile fallback");
    match cmyk_pixels {
        icc::StraightPixels::Rgb(values) => assert_eq!(values, vec![10, 20, 30]),
        _ => panic!("CMYK ICC must not change pixel layout"),
    }

    // A valid confirmed-linear profile visibly changes mid gray.
    let mut linear = icc::StraightPixels::Rgb(vec![128, 128, 128]);
    linear.apply_icc(Some(LINEAR_ICC)).expect("linear ICC conversion");
    match linear {
        icc::StraightPixels::Rgb(values) => {
            assert!(values[0] > 170, "expected brightened gray, got {values:?}");
            assert_eq!(values[0], values[1]);
            assert_eq!(values[1], values[2]);
        }
        _ => panic!("RGB ICC must keep RGB layout"),
    }

    // A gray profile converts Gray and GrayAlpha layouts, preserving alpha.
    let mut gray = icc::StraightPixels::Gray(vec![128, 64]);
    gray.apply_icc(Some(GRAY_LINEAR_ICC)).expect("gray ICC conversion");
    match gray {
        icc::StraightPixels::Rgb(values) => {
            assert_eq!(values.len(), 6);
            assert!(values[0] > 170);
            assert_eq!(values[0], values[1]);
            assert_eq!(values[1], values[2]);
        }
        _ => panic!("gray ICC must expand to RGB"),
    }

    let mut gray_alpha = icc::StraightPixels::GrayAlpha(vec![128, 64, 128, 255]);
    gray_alpha.apply_icc(Some(GRAY_LINEAR_ICC)).expect("gray-alpha ICC conversion");
    match gray_alpha {
        icc::StraightPixels::Rgba(values) => {
            assert_eq!(values.len(), 8);
            assert!(values[0] > 170);
            assert_eq!(values[3], 64);
            assert_eq!(values[7], 255);
        }
        _ => panic!("gray-alpha ICC must expand to RGBA"),
    }
}

#[test]
fn jpeg_preview_small_non_jpeg_and_missing() {
    for small in ["jpeg_rgb.jpg", "jpeg_orient6.jpg"] {
        assert!(
            decode_preview_file(&fixture_path(small))
                .expect("small JPEG preview")
                .is_none(),
            "{small} should defer to full decode"
        );
    }
    for non_jpeg in ["png_rgb.png", "tiff_rgb.tiff", "bmp_rgb24.bmp"] {
        assert!(
            decode_preview_file(&fixture_path(non_jpeg))
                .expect("non-JPEG preview")
                .is_none(),
            "{non_jpeg} is not a JPEG"
        );
    }
    assert!(decode_preview_file(&fixture_path("missing_preview_file.jpg")).is_err());
}

#[test]
fn jpeg_preview_large_downscales_and_matches_full() {
    let preview = decode_preview_file(&fixture_path("jpeg_large.jpg"))
        .expect("preview decode")
        .expect("expected a large JPEG preview");
    assert_eq!((preview.display_width, preview.display_height), (2048, 1024));
    assert_eq!((preview.image.width, preview.image.height), (1024, 512));
    let longest = preview.image.width.max(preview.image.height);
    assert!((512..=1024).contains(&longest), "preview longest side {longest}");
    assert_eq!(preview.image.data.len(), 1024 * 512 * 4);

    // Embedded linear ICC is applied to the preview: gray 128 -> ~188.
    let gray_preview = average_region(&preview.image, 256, 128, 16);
    assert!(
        gray_preview[0] > 165.0 && gray_preview[0] < 215.0,
        "preview ICC gray quadrant {gray_preview:?}"
    );
    assert!((gray_preview[0] - gray_preview[2]).abs() < 4.0, "{gray_preview:?}");
    assert!((gray_preview[3] - 255.0).abs() < 0.01);

    let full = decode_bytes(JPEG_LARGE).expect("full large JPEG decode");
    assert_eq!((full.width, full.height), (2048, 1024));
    let gray_full = average_region(&full, 512, 256, 32);
    assert!(
        gray_full[0] > 165.0 && gray_full[0] < 215.0,
        "full ICC gray quadrant {gray_full:?}"
    );

    // Preview and full decode agree in all four quadrants.
    let samples = [
        (256, 128, 512, 256),
        (768, 128, 1536, 256),
        (256, 384, 512, 768),
        (768, 384, 1536, 768),
    ];
    for (px, py, fx, fy) in samples {
        let p = average_region(&preview.image, px, py, 12);
        let f = average_region(&full, fx, fy, 24);
        for channel in 0..4 {
            assert!(
                (p[channel] - f[channel]).abs() <= 30.0,
                "preview/full mismatch at ({px},{py}) channel {channel}: preview {p:?}, full {f:?}"
            );
        }
    }
}

#[test]
fn jpeg_preview_large_applies_exif_orientation() {
    let preview = decode_preview_file(&fixture_path("jpeg_large_orient6.jpg"))
        .expect("preview decode")
        .expect("expected an oriented large JPEG preview");
    // Stored 1600x800 with orientation 6 -> full display 800x1600.
    assert_eq!((preview.display_width, preview.display_height), (800, 1600));
    // 5/8 scale is 1000x500, then orientation 6 swaps axes -> 500x1000.
    assert_eq!((preview.image.width, preview.image.height), (500, 1000));
    let longest = preview.image.width.max(preview.image.height);
    assert!((512..=1024).contains(&longest), "preview longest side {longest}");

    // Displayed quadrants after 90-degree CW rotation:
    // top-left blue, top-right red, bottom-left yellow, bottom-right green.
    let tl = average_region(&preview.image, 125, 250, 16);
    assert!(tl[0] > tl[1] + 80.0 && tl[0] > tl[2] + 80.0, "TL should be blue: {tl:?}");
    let tr = average_region(&preview.image, 375, 250, 16);
    assert!(tr[2] > tr[0] + 80.0 && tr[2] > tr[1] + 80.0, "TR should be red: {tr:?}");
    let bl = average_region(&preview.image, 125, 750, 16);
    assert!(
        bl[0] < 100.0 && bl[2] > 150.0 && bl[1] > 140.0,
        "BL should be yellow: {bl:?}"
    );
    let br = average_region(&preview.image, 375, 750, 16);
    assert!(br[1] > br[0] + 80.0 && br[1] > br[2] + 80.0, "BR should be green: {br:?}");

    let full = decode_bytes(JPEG_LARGE_ORIENT6).expect("full oriented JPEG decode");
    assert_eq!((full.width, full.height), (800, 1600));
    let tl_full = average_region(&full, 200, 400, 32);
    assert!(
        tl_full[0] > tl_full[1] + 80.0 && tl_full[0] > tl_full[2] + 80.0,
        "full TL should be blue: {tl_full:?}"
    );
    let br_full = average_region(&full, 600, 1200, 32);
    assert!(
        br_full[1] > br_full[0] + 80.0 && br_full[1] > br_full[2] + 80.0,
        "full BR should be green: {br_full:?}"
    );
}

#[test]
fn jpeg_preview_truncated_is_safe() {
    let result = decode_preview_file(&fixture_path("jpeg_truncated.jpg"));
    assert!(
        matches!(result, Ok(None) | Err(_)),
        "truncated JPEG preview must fail or defer: {result:?}"
    );
}

#[test]
fn downsample_bgra_to_fit_preserves_color_and_aspect() {
    let img = ImageBuffer::filled(200, 100, [10, 20, 30, 255]);
    let scaled = downsample_bgra_to_fit(img, 64).expect("downsample");
    assert_eq!((scaled.width, scaled.height), (64, 32));
    for px in scaled.data.chunks_exact(4) {
        assert_eq!(px, [10, 20, 30, 255]);
    }
    let unchanged = downsample_bgra_to_fit(ImageBuffer::filled(32, 16, [1, 2, 3, 4]), 64)
        .expect("no-op downsample");
    assert_eq!((unchanged.width, unchanged.height), (32, 16));
}

