use super::*;
mod icc_preview;

macro_rules! fixture {
    ($name:literal) => {
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/",
            $name
        ))
    };
}

const JPEG_RGB: &[u8] = fixture!("jpeg_rgb.jpg");
const JPEG_GRAY: &[u8] = fixture!("jpeg_gray.jpg");
const JPEG_PROGRESSIVE: &[u8] = fixture!("jpeg_progressive.jpg");
const JPEG_ORIENT6: &[u8] = fixture!("jpeg_orient6.jpg");
const LINEAR_ICC: &[u8] = fixture!("linear_rgb.icc");
const PNG_LINEAR_UNTAGGED: &[u8] = fixture!("png_linear_untagged.png");
const PNG_LINEAR_ICC: &[u8] = fixture!("png_linear_icc.png");
const PNG_INVALID_ICC: &[u8] = fixture!("png_invalid_icc.png");
const PNG_SRGB_ICC: &[u8] = fixture!("png_srgb_icc.png");
const GRAY_LINEAR_ICC: &[u8] = fixture!("gray_linear.icc");
const PNG_GRAY_ICC: &[u8] = fixture!("png_gray_icc.png");
const PNG_GRAY_ICC_UNTAGGED: &[u8] = fixture!("png_gray_icc_untagged.png");
const TIFF_LINEAR_UNTAGGED: &[u8] = fixture!("tiff_linear_untagged.tiff");
const TIFF_LINEAR_ICC: &[u8] = fixture!("tiff_linear_icc.tiff");
const TIFF_INVALID_ICC: &[u8] = fixture!("tiff_invalid_icc.tiff");
const JPEG_LINEAR_UNTAGGED: &[u8] = fixture!("jpeg_linear_untagged.jpg");
const JPEG_LINEAR_ICC: &[u8] = fixture!("jpeg_linear_icc.jpg");
const JPEG_ICC_MULTICHUNK: &[u8] = fixture!("jpeg_icc_multichunk.jpg");
const JPEG_INVALID_ICC: &[u8] = fixture!("jpeg_invalid_icc.jpg");
const JPEG_LARGE: &[u8] = fixture!("jpeg_large.jpg");
const JPEG_LARGE_ORIENT6: &[u8] = fixture!("jpeg_large_orient6.jpg");
const PNG_RGB: &[u8] = fixture!("png_rgb.png");
const PNG_RGBA: &[u8] = fixture!("png_rgba.png");
const PNG_PALETTE: &[u8] = fixture!("png_palette.png");
const PNG_GRAY_ALPHA: &[u8] = fixture!("png_gray_alpha.png");
const PNG_RGB16: &[u8] = fixture!("png_rgb16.png");
const PNG_GRAY16: &[u8] = fixture!("png_gray16.png");
const PNG_GRAY1: &[u8] = fixture!("png_gray1.png");
const PNG_ORIENT6: &[u8] = fixture!("png_orient6.png");
const PNG_TOO_LARGE: &[u8] = fixture!("png_too_large.png");
const TIFF_RGB: &[u8] = fixture!("tiff_rgb.tiff");
const TIFF_RGBA: &[u8] = fixture!("tiff_rgba.tiff");
const TIFF_GRAY: &[u8] = fixture!("tiff_gray.tiff");
const TIFF_RGB16: &[u8] = fixture!("tiff_rgb16.tiff");
const TIFF_GRAY16: &[u8] = fixture!("tiff_gray16.tiff");
const TIFF_ORIENT6: &[u8] = fixture!("tiff_orient6.tiff");
const BMP_RGB24: &[u8] = fixture!("bmp_rgb24.bmp");
const BMP_RGB32: &[u8] = fixture!("bmp_rgb32.bmp");
const BMP_TOPDOWN: &[u8] = fixture!("bmp_topdown.bmp");
const WEBP_LOSSY: &[u8] = fixture!("webp_lossy.webp");
const WEBP_LOSSLESS: &[u8] = fixture!("webp_lossless.webp");
const WEBP_RGBA: &[u8] = fixture!("webp_rgba.webp");
const WEBP_ORIENT6: &[u8] = fixture!("webp_orient6.webp");
const WEBP_LINEAR_UNTAGGED: &[u8] = fixture!("webp_linear_untagged.webp");
const WEBP_LINEAR_ICC: &[u8] = fixture!("webp_linear_icc.webp");
const GIF_RGB: &[u8] = fixture!("gif_rgb.gif");
const GIF_RGBA: &[u8] = fixture!("gif_rgba.gif");
const GIF_ANIMATED: &[u8] = fixture!("gif_animated.gif");
const ICO_MULTI: &[u8] = fixture!("ico_multi.ico");
const ICO_PNG: &[u8] = fixture!("ico_png.ico");
const ICO_BMP_ALPHA: &[u8] = fixture!("ico_bmp_alpha.ico");
const SVG_BASIC: &[u8] = fixture!("svg_basic.svg");
const SVG_ALPHA: &[u8] = fixture!("svg_alpha.svg");
const SVG_VIEWBOX: &[u8] = fixture!("svg_viewbox.svg");
const SVG_TOO_LARGE: &[u8] = fixture!("svg_too_large.svg");

fn bgra(r: u8, g: u8, b: u8) -> [u8; 4] {
    [b, g, r, 255]
}

fn pixel(img: &ImageBuffer, x: u32, y: u32) -> [u8; 4] {
    let index = ((y * img.width + x) * 4) as usize;
    img.data[index..index + 4]
        .try_into()
        .expect("pixel in bounds")
}

fn assert_pixel_eq(img: &ImageBuffer, x: u32, y: u32, expected: [u8; 4]) {
    assert_eq!(pixel(img, x, y), expected, "pixel at ({x}, {y})");
}

fn assert_pixel_near(img: &ImageBuffer, x: u32, y: u32, expected: [u8; 4], tolerance: i32) {
    let got = pixel(img, x, y);
    for channel in 0..4 {
        let diff = (i32::from(got[channel]) - i32::from(expected[channel])).abs();
        assert!(
            diff <= tolerance,
            "pixel ({x}, {y}) channel {channel}: got {got:?}, expected {expected:?} (tolerance {tolerance})"
        );
    }
}

fn average_region(img: &ImageBuffer, center_x: u32, center_y: u32, radius: u32) -> [f64; 4] {
    let x0 = center_x.saturating_sub(radius);
    let x1 = (center_x + radius).min(img.width - 1);
    let y0 = center_y.saturating_sub(radius);
    let y1 = (center_y + radius).min(img.height - 1);
    let mut sums = [0u64; 4];
    let mut count = 0u64;
    for y in y0..=y1 {
        for x in x0..=x1 {
            let p = pixel(img, x, y);
            for channel in 0..4 {
                sums[channel] += u64::from(p[channel]);
            }
            count += 1;
        }
    }
    let count = count as f64;
    [
        sums[0] as f64 / count,
        sums[1] as f64 / count,
        sums[2] as f64 / count,
        sums[3] as f64 / count,
    ]
}

fn assert_linear_icc_rgba_conversion(untagged: &ImageBuffer, tagged: &ImageBuffer) {
    assert_eq!((tagged.width, tagged.height), (untagged.width, untagged.height));
    // (0,0) opaque mid gray (128) with linear gamma profile -> ~sRGB 188.
    let gray_untagged = pixel(untagged, 0, 0);
    let gray_tagged = pixel(tagged, 0, 0);
    assert_eq!(gray_untagged[3], 255);
    assert_eq!(gray_tagged[3], 255);
    assert_eq!(gray_tagged[0], gray_tagged[1]);
    assert_eq!(gray_tagged[1], gray_tagged[2]);
    assert!(
        gray_tagged[0] > gray_untagged[0] + 30,
        "linear gray must brighten: untagged {gray_untagged:?}, tagged {gray_tagged:?}"
    );
    assert!(gray_tagged[0] > 165 && gray_tagged[0] < 210, "{gray_tagged:?}");

    // (1,0) saturated red stays approximately red in both.
    let red_untagged = pixel(untagged, 1, 0);
    let red_tagged = pixel(tagged, 1, 0);
    assert_eq!(red_tagged[3], 255);
    assert!((i32::from(red_tagged[2]) - 255).abs() <= 2);
    assert!(red_tagged[0] <= 2 && red_tagged[1] <= 2);
    assert!((i32::from(red_tagged[2]) - i32::from(red_untagged[2])).abs() <= 2);
    assert!((i32::from(red_tagged[1]) - i32::from(red_untagged[1])).abs() <= 2);

    // (0,1) semi-transparent gray (alpha 64): alpha preserved and channels
    // premultiplied AFTER ICC conversion.
    let semi = pixel(tagged, 0, 1);
    assert_eq!(semi[3], 64);
    let expected = ((u32::from(gray_tagged[0]) * 64 + 127) / 255) as u8;
    assert_eq!(semi[0], expected);
    assert_eq!(semi[1], expected);
    assert_eq!(semi[2], expected);
    assert_eq!(pixel(untagged, 0, 1)[3], 64);

    // (1,1) semi-transparent green (0,128,0,128): green brightens, alpha stays 128.
    let green_untagged = pixel(untagged, 1, 1);
    let green_tagged = pixel(tagged, 1, 1);
    assert_eq!(green_tagged[3], 128);
    assert_eq!(green_untagged[3], 128);
    assert_eq!(green_tagged[0], 0);
    assert_eq!(green_tagged[2], 0);
    assert!(
        green_tagged[1] > green_untagged[1] + 15,
        "green must brighten: untagged {green_untagged:?}, tagged {green_tagged:?}"
    );
}

#[test]
fn supported_extensions_are_case_insensitive() {
    for name in [
        "a.jpg", "a.JPEG", "a.Png", "a.tif", "a.TIFF", "a.Bmp", "a.webp", "a.WEBP", "a.gif",
        "a.GIF", "a.ico", "a.ICO", "a.svg", "a.SVG",
    ] {
        assert!(is_supported_extension(Path::new(name)), "{name}");
    }
    for name in ["a.avif", "a.heic", "a.svgz", "a.jpg.txt", "jpg", "a."] {
        assert!(!is_supported_extension(Path::new(name)), "{name}");
    }
}

#[test]
fn decode_bytes_rejects_garbage_and_empty_input() {
    let png_signature = b"\x89PNG\r\n\x1a\n";
    for garbage in [
        &b""[..],
        &b"not an image at all"[..],
        &b"\x00\x01\x02\x03"[..],
        &b"GIF89a"[..],
        png_signature,
        &b"RIFF\0\0\0\0WEBP"[..],
        &b"GIF89a"[..],
        &b"\0\0\x01\0\0\0"[..],
        &b"<svg"[..],
    ] {
        let err = decode_bytes(garbage).expect_err("garbage must fail");
        assert!(!err.is_empty());
    }
    // Magic bytes alone reach a decoder and still fail cleanly.
    for truncated in [&b"BM"[..], &b"\xFF\xD8"[..], &b"II*\0"[..], &b"MM\0*"[..]] {
        assert!(decode_bytes(truncated).is_err());
    }
}

#[test]
fn decode_bytes_rejects_truncated_images() {
    let cases: [(&str, &[u8]); 8] = [
        ("jpeg", &JPEG_RGB[..JPEG_RGB.len() / 2]),
        ("png", &PNG_RGBA[..PNG_RGBA.len() / 2]),
        ("tiff", &TIFF_RGB[..TIFF_RGB.len() / 2]),
        ("bmp", &BMP_RGB24[..BMP_RGB24.len() - 5]),
        ("webp", &WEBP_LOSSY[..WEBP_LOSSY.len() / 2]),
        ("gif", &GIF_RGB[..GIF_RGB.len() / 2]),
        ("ico", &ICO_PNG[..ICO_PNG.len() / 2]),
        ("svg", &SVG_BASIC[..SVG_BASIC.len() / 2]),
    ];
    for (name, bytes) in cases {
        let result = decode_bytes(bytes);
        assert!(result.is_err(), "truncated {name} should fail: {result:?}");
    }
}

#[test]
fn dimension_guards_reject_absurd_sizes() {
    assert!(validate_dimensions(0, 1).is_err());
    assert!(validate_dimensions(1, 0).is_err());
    assert!(validate_dimensions(MAX_DIMENSION + 1, 1).is_err());
    assert!(validate_dimensions(1, MAX_DIMENSION + 1).is_err());
    assert!(validate_dimensions(20_000, 20_000).is_err());
    assert!(validate_dimensions(20_000, 10_000).is_ok());

    let err = decode_bytes(PNG_TOO_LARGE).expect_err("oversized PNG must fail");
    assert!(
        err.contains("exceed"),
        "error should explain the limit: {err}"
    );

    let err = decode_bytes(SVG_TOO_LARGE).expect_err("oversized SVG must fail");
    assert!(
        err.contains("exceed"),
        "SVG error should explain the limit: {err}"
    );
}

#[test]
fn jpeg_rgb_decodes_known_colors() {
    let img = decode_bytes(JPEG_RGB).expect("decode RGB JPEG");
    assert_eq!((img.width, img.height), (4, 4));
    assert_eq!(img.data.len(), 4 * 4 * 4);
    let expected = [
        (255, 0, 0), (0, 255, 0), (0, 0, 255), (255, 255, 0),
        (0, 255, 255), (255, 0, 255), (255, 255, 255), (0, 0, 0),
        (128, 64, 32), (32, 64, 128), (200, 100, 50), (50, 100, 200),
        (10, 20, 30), (240, 230, 220), (90, 180, 45), (45, 90, 180),
    ];
    for (index, (r, g, b)) in expected.into_iter().enumerate() {
        let x = (index % 4) as u32;
        let y = (index / 4) as u32;
        assert_pixel_near(&img, x, y, bgra(r, g, b), 18);
    }
}

#[test]
fn jpeg_progressive_and_grayscale_decode() {
    let progressive = decode_bytes(JPEG_PROGRESSIVE).expect("decode progressive JPEG");
    assert_eq!((progressive.width, progressive.height), (4, 4));
    assert_pixel_near(&progressive, 0, 0, bgra(255, 0, 0), 20);
    assert_pixel_near(&progressive, 2, 0, bgra(0, 0, 255), 20);

    let gray = decode_bytes(JPEG_GRAY).expect("decode grayscale JPEG");
    assert_eq!((gray.width, gray.height), (4, 4));
    let levels = [
        0, 32, 64, 96, 128, 160, 192, 224,
        255, 16, 48, 80, 112, 144, 176, 208,
    ];
    for (index, level) in levels.into_iter().enumerate() {
        let x = (index % 4) as u32;
        let y = (index / 4) as u32;
        let expected = [level, level, level, 255];
        assert_pixel_near(&gray, x, y, expected, 14);
    }
}

#[test]
fn jpeg_exif_orientation_6_is_applied() {
    let img = decode_bytes(JPEG_ORIENT6).expect("decode orientation JPEG");
    // Stored 3x2, EXIF orientation 6 rotates 90 degrees clockwise -> 2x3.
    assert_eq!((img.width, img.height), (2, 3));
    // Displayed rows: yellow/red, cyan/green, magenta/blue.
    let expected = [
        [(255, 255, 0), (255, 0, 0)],
        [(0, 255, 255), (0, 255, 0)],
        [(255, 0, 255), (0, 0, 255)],
    ];
    for (y, row) in expected.into_iter().enumerate() {
        for (x, (r, g, b)) in row.into_iter().enumerate() {
            assert_pixel_near(&img, x as u32, y as u32, bgra(r, g, b), 20);
        }
    }
}

#[test]
fn all_exif_orientations_transform_correctly() {
    let a = [1u8, 2, 3, 255];
    let b = [4, 5, 6, 255];
    let c = [7, 8, 9, 128];
    let d = [10, 11, 12, 200];
    let e = [13, 14, 15, 0];
    let f = [16, 17, 18, 255];
    // Stored 3x2 image:  A B C / D E F
    let src: Vec<u8> = [a, b, c, d, e, f].concat();
    let expected: [(u32, u32, Vec<[u8; 4]>); 8] = [
        (3, 2, vec![a, b, c, d, e, f]),
        (3, 2, vec![c, b, a, f, e, d]),
        (3, 2, vec![f, e, d, c, b, a]),
        (3, 2, vec![d, e, f, a, b, c]),
        (2, 3, vec![a, d, b, e, c, f]),
        (2, 3, vec![d, a, e, b, f, c]),
        (2, 3, vec![f, c, e, b, d, a]),
        (2, 3, vec![c, f, b, e, a, d]),
    ];
    for (index, (width, height, pixels)) in expected.into_iter().enumerate() {
        let orientation = (index + 1) as u16;
        let out = apply_orientation(ImageBuffer::new(3, 2, src.clone()), orientation);
        assert_eq!((out.width, out.height), (width, height), "orientation {orientation}");
        let expected_data: Vec<u8> = pixels.into_iter().flatten().collect();
        assert_eq!(out.data, expected_data, "orientation {orientation}");
    }
}

#[test]
fn exif_parser_reads_little_and_big_endian_orientation() {
    // Little-endian TIFF header, IFD0 at offset 8 with one Orientation entry.
    let mut le = vec![b'I', b'I', 42, 0, 8, 0, 0, 0, 1, 0];
    le.extend_from_slice(&0x0112u16.to_le_bytes());
    le.extend_from_slice(&3u16.to_le_bytes());
    le.extend_from_slice(&1u32.to_le_bytes());
    le.extend_from_slice(&6u16.to_le_bytes());
    le.extend_from_slice(&[0, 0]);
    le.extend_from_slice(&0u32.to_le_bytes());
    assert_eq!(exif::parse_orientation(&le), Some(6));
    let mut prefixed = b"Exif\0\0".to_vec();
    prefixed.extend_from_slice(&le);
    assert_eq!(exif::parse_orientation(&prefixed), Some(6));

    // Big-endian TIFF header with the same entry.
    let mut be = vec![b'M', b'M', 0, 42, 0, 0, 0, 8, 0, 1];
    be.extend_from_slice(&0x0112u16.to_be_bytes());
    be.extend_from_slice(&3u16.to_be_bytes());
    be.extend_from_slice(&1u32.to_be_bytes());
    be.extend_from_slice(&8u16.to_be_bytes());
    be.extend_from_slice(&[0, 0]);
    be.extend_from_slice(&0u32.to_be_bytes());
    assert_eq!(exif::parse_orientation(&be), Some(8));

    assert_eq!(exif::parse_orientation(b"not exif"), None);
    assert_eq!(exif::parse_orientation(&le[..12]), None);
}

#[test]
fn png_rgba_premultiplies_alpha() {
    let img = decode_bytes(PNG_RGBA).expect("decode RGBA PNG");
    assert_eq!((img.width, img.height), (2, 2));
    assert_pixel_eq(&img, 0, 0, [0, 0, 255, 255]);
    assert_pixel_eq(&img, 1, 0, [0, 128, 0, 128]);
    assert_pixel_eq(&img, 0, 1, [0, 0, 0, 0]);
    assert_pixel_eq(&img, 1, 1, [50, 38, 25, 64]);
}

#[test]
fn png_rgb_palette_gray_and_16bit_decode() {
    let rgb = decode_bytes(PNG_RGB).expect("decode RGB PNG");
    assert_eq!((rgb.width, rgb.height), (2, 2));
    assert_pixel_eq(&rgb, 0, 0, [0, 0, 255, 255]);
    assert_pixel_eq(&rgb, 1, 0, [0, 255, 0, 255]);
    assert_pixel_eq(&rgb, 0, 1, [255, 0, 0, 255]);
    assert_pixel_eq(&rgb, 1, 1, [30, 20, 10, 255]);

    let palette = decode_bytes(PNG_PALETTE).expect("decode palette PNG");
    assert_pixel_eq(&palette, 0, 0, [0, 0, 255, 255]);
    assert_pixel_eq(&palette, 1, 0, [0, 0, 0, 0]);
    assert_pixel_eq(&palette, 0, 1, [255, 0, 0, 255]);
    assert_pixel_eq(&palette, 1, 1, [250, 250, 250, 255]);

    let gray_alpha = decode_bytes(PNG_GRAY_ALPHA).expect("decode gray-alpha PNG");
    assert_eq!((gray_alpha.width, gray_alpha.height), (2, 1));
    assert_pixel_eq(&gray_alpha, 0, 0, [100, 100, 100, 255]);
    assert_pixel_eq(&gray_alpha, 1, 0, [100, 100, 100, 128]);

    let rgb16 = decode_bytes(PNG_RGB16).expect("decode 16-bit RGB PNG");
    assert_pixel_eq(&rgb16, 0, 0, [0, 0, 255, 255]);
    assert_pixel_eq(&rgb16, 1, 0, [64, 255, 128, 255]);

    let gray16 = decode_bytes(PNG_GRAY16).expect("decode 16-bit gray PNG");
    assert_pixel_eq(&gray16, 0, 0, [255, 255, 255, 255]);
    assert_pixel_eq(&gray16, 1, 0, [128, 128, 128, 255]);

    let gray1 = decode_bytes(PNG_GRAY1).expect("decode 1-bit gray PNG");
    assert_pixel_eq(&gray1, 0, 0, [0, 0, 0, 255]);
    assert_pixel_eq(&gray1, 1, 0, [255, 255, 255, 255]);
}

#[test]
fn png_exif_orientation_is_applied() {
    let img = decode_bytes(PNG_ORIENT6).expect("decode orientation PNG");
    assert_eq!((img.width, img.height), (2, 3));
    assert_pixel_eq(&img, 0, 0, [0, 255, 255, 255]);
    assert_pixel_eq(&img, 1, 0, [0, 0, 255, 255]);
    assert_pixel_eq(&img, 0, 1, [255, 255, 0, 255]);
    assert_pixel_eq(&img, 1, 1, [0, 255, 0, 255]);
    assert_pixel_eq(&img, 0, 2, [255, 0, 255, 255]);
    assert_pixel_eq(&img, 1, 2, [255, 0, 0, 255]);
}

#[test]
fn tiff_rgb_rgba_gray_and_16bit_decode() {
    let rgb = decode_bytes(TIFF_RGB).expect("decode RGB TIFF");
    assert_eq!((rgb.width, rgb.height), (2, 2));
    assert_pixel_eq(&rgb, 0, 0, [0, 0, 255, 255]);
    assert_pixel_eq(&rgb, 1, 0, [0, 255, 0, 255]);
    assert_pixel_eq(&rgb, 0, 1, [255, 0, 0, 255]);
    assert_pixel_eq(&rgb, 1, 1, [30, 20, 10, 255]);

    let rgba = decode_bytes(TIFF_RGBA).expect("decode RGBA TIFF");
    assert_pixel_eq(&rgba, 0, 0, [0, 0, 255, 255]);
    assert_pixel_eq(&rgba, 1, 0, [0, 128, 0, 128]);
    assert_pixel_eq(&rgba, 0, 1, [0, 0, 0, 0]);
    assert_pixel_eq(&rgba, 1, 1, [50, 38, 25, 64]);

    let gray = decode_bytes(TIFF_GRAY).expect("decode gray TIFF");
    assert_pixel_eq(&gray, 0, 0, [50, 50, 50, 255]);
    assert_pixel_eq(&gray, 1, 0, [200, 200, 200, 255]);

    let rgb16 = decode_bytes(TIFF_RGB16).expect("decode 16-bit RGB TIFF");
    assert_pixel_eq(&rgb16, 0, 0, [0, 0, 255, 255]);
    assert_pixel_eq(&rgb16, 1, 0, [64, 255, 128, 255]);

    let gray16 = decode_bytes(TIFF_GRAY16).expect("decode 16-bit gray TIFF");
    assert_pixel_eq(&gray16, 0, 0, [255, 255, 255, 255]);
    assert_pixel_eq(&gray16, 1, 0, [128, 128, 128, 255]);
}

#[test]
fn tiff_orientation_tag_is_applied() {
    let img = decode_bytes(TIFF_ORIENT6).expect("decode orientation TIFF");
    assert_eq!((img.width, img.height), (2, 3));
    assert_pixel_eq(&img, 0, 0, [0, 255, 255, 255]);
    assert_pixel_eq(&img, 1, 0, [0, 0, 255, 255]);
    assert_pixel_eq(&img, 0, 1, [255, 255, 0, 255]);
    assert_pixel_eq(&img, 1, 1, [0, 255, 0, 255]);
    assert_pixel_eq(&img, 0, 2, [255, 0, 255, 255]);
    assert_pixel_eq(&img, 1, 2, [255, 0, 0, 255]);
}

#[test]
fn bmp_24_32_and_topdown_decode() {
    for bytes in [BMP_RGB24, BMP_RGB32, BMP_TOPDOWN] {
        let img = decode_bytes(bytes).expect("decode BMP");
        assert_eq!((img.width, img.height), (2, 2));
        assert_pixel_eq(&img, 0, 0, [0, 0, 255, 255]);
        assert_pixel_eq(&img, 1, 0, [0, 255, 0, 255]);
        assert_pixel_eq(&img, 0, 1, [255, 0, 0, 255]);
        assert_pixel_eq(&img, 1, 1, [30, 20, 10, 255]);
    }
}

#[test]
fn bmp_rejects_unsupported_variants() {
    let mut compressed = BMP_RGB24.to_vec();
    compressed[30..34].copy_from_slice(&1u32.to_le_bytes());
    let err = decode_bytes(&compressed).expect_err("compressed BMP must fail");
    assert!(err.contains("compression"), "{err}");

    let mut low_depth = BMP_RGB24.to_vec();
    low_depth[28..30].copy_from_slice(&16u16.to_le_bytes());
    let err = decode_bytes(&low_depth).expect_err("16-bit BMP must fail");
    assert!(err.contains("bit depth"), "{err}");

    let mut bad_header = BMP_RGB24.to_vec();
    bad_header[14..18].copy_from_slice(&8u32.to_le_bytes());
    assert!(decode_bytes(&bad_header).is_err());
}

#[test]
fn webp_lossy_and_lossless_decode() {
    let lossy = decode_bytes(WEBP_LOSSY).expect("decode lossy WebP");
    assert_eq!((lossy.width, lossy.height), (8, 8));
    assert_pixel_near(&lossy, 1, 1, bgra(255, 0, 0), 35);
    assert_pixel_near(&lossy, 6, 1, bgra(0, 255, 0), 35);
    assert_pixel_near(&lossy, 1, 6, bgra(0, 0, 255), 35);
    assert_pixel_near(&lossy, 6, 6, bgra(255, 255, 0), 35);

    let lossless = decode_bytes(WEBP_LOSSLESS).expect("decode lossless WebP");
    assert_eq!((lossless.width, lossless.height), (4, 4));
    assert_eq!(lossless.data.len(), 4 * 4 * 4);
    let expected = [
        (255, 0, 0), (0, 255, 0), (0, 0, 255), (255, 255, 0),
        (0, 255, 255), (255, 0, 255), (255, 255, 255), (0, 0, 0),
        (128, 64, 32), (32, 64, 128), (200, 100, 50), (50, 100, 200),
        (10, 20, 30), (240, 230, 220), (90, 180, 45), (45, 90, 180),
    ];
    for (index, (r, g, b)) in expected.into_iter().enumerate() {
        let x = (index % 4) as u32;
        let y = (index / 4) as u32;
        assert_pixel_eq(&lossless, x, y, bgra(r, g, b));
    }
}

#[test]
fn webp_rgba_premultiplies_alpha() {
    let img = decode_bytes(WEBP_RGBA).expect("decode RGBA WebP");
    assert_eq!((img.width, img.height), (2, 2));
    assert_pixel_eq(&img, 0, 0, [0, 0, 255, 255]);
    assert_pixel_eq(&img, 1, 0, [0, 128, 0, 128]);
    assert_pixel_eq(&img, 0, 1, [0, 0, 0, 0]);
    assert_pixel_eq(&img, 1, 1, [50, 38, 25, 64]);
}

#[test]
fn webp_exif_orientation_is_applied() {
    let img = decode_bytes(WEBP_ORIENT6).expect("decode orientation WebP");
    // Stored 3x2, EXIF orientation 6 rotates 90 degrees clockwise -> 2x3.
    assert_eq!((img.width, img.height), (2, 3));
    assert_pixel_eq(&img, 0, 0, [0, 255, 255, 255]);
    assert_pixel_eq(&img, 1, 0, [0, 0, 255, 255]);
    assert_pixel_eq(&img, 0, 1, [255, 255, 0, 255]);
    assert_pixel_eq(&img, 1, 1, [0, 255, 0, 255]);
    assert_pixel_eq(&img, 0, 2, [255, 0, 255, 255]);
    assert_pixel_eq(&img, 1, 2, [255, 0, 0, 255]);
}

#[test]
fn gif_static_transparency_and_animation_first_frame() {
    let rgb = decode_bytes(GIF_RGB).expect("decode GIF");
    assert_eq!((rgb.width, rgb.height), (4, 4));
    assert_eq!(rgb.data.len(), 4 * 4 * 4);
    let expected = [
        (255, 0, 0), (0, 255, 0), (0, 0, 255), (255, 255, 0),
        (0, 255, 255), (255, 0, 255), (255, 255, 255), (0, 0, 0),
        (128, 64, 32), (32, 64, 128), (200, 100, 50), (50, 100, 200),
        (10, 20, 30), (240, 230, 220), (90, 180, 45), (45, 90, 180),
    ];
    for (index, (r, g, b)) in expected.into_iter().enumerate() {
        let x = (index % 4) as u32;
        let y = (index / 4) as u32;
        assert_pixel_eq(&rgb, x, y, bgra(r, g, b));
    }

    let rgba = decode_bytes(GIF_RGBA).expect("decode transparent GIF");
    assert_eq!((rgba.width, rgba.height), (2, 2));
    assert_pixel_eq(&rgba, 0, 0, bgra(255, 0, 0));
    assert_pixel_eq(&rgba, 1, 0, bgra(0, 255, 0));
    assert_pixel_eq(&rgba, 0, 1, [0, 0, 0, 0]);
    assert_pixel_eq(&rgba, 1, 1, bgra(100, 150, 200));

    let animated = decode_bytes(GIF_ANIMATED).expect("decode animated GIF");
    assert_eq!((animated.width, animated.height), (2, 2));
    assert_pixel_eq(&animated, 0, 0, bgra(255, 0, 0));
    assert_pixel_eq(&animated, 1, 0, bgra(0, 255, 0));
    assert_pixel_eq(&animated, 0, 1, bgra(0, 0, 255));
    assert_pixel_eq(&animated, 1, 1, bgra(255, 255, 0));
}

#[test]
fn ico_decodes_largest_png_bmp_and_alpha_entries() {
    let multi = decode_bytes(ICO_MULTI).expect("decode multi-entry ICO");
    assert_eq!((multi.width, multi.height), (32, 32));
    assert_pixel_eq(&multi, 4, 4, bgra(255, 0, 0));
    assert_pixel_eq(&multi, 27, 4, bgra(0, 255, 0));
    assert_pixel_eq(&multi, 4, 27, bgra(0, 0, 255));
    assert_pixel_eq(&multi, 27, 27, bgra(255, 255, 0));

    let png = decode_bytes(ICO_PNG).expect("decode PNG-entry ICO");
    assert_eq!((png.width, png.height), (4, 4));
    let expected = [
        (255, 0, 0), (0, 255, 0), (0, 0, 255), (255, 255, 0),
        (0, 255, 255), (255, 0, 255), (255, 255, 255), (0, 0, 0),
        (128, 64, 32), (32, 64, 128), (200, 100, 50), (50, 100, 200),
        (10, 20, 30), (240, 230, 220), (90, 180, 45), (45, 90, 180),
    ];
    for (index, (r, g, b)) in expected.into_iter().enumerate() {
        let x = (index % 4) as u32;
        let y = (index / 4) as u32;
        assert_pixel_eq(&png, x, y, bgra(r, g, b));
    }

    let alpha = decode_bytes(ICO_BMP_ALPHA).expect("decode BMP-entry ICO");
    assert_eq!((alpha.width, alpha.height), (2, 2));
    assert_pixel_eq(&alpha, 0, 0, [0, 0, 255, 255]);
    assert_pixel_eq(&alpha, 1, 0, [0, 128, 0, 128]);
    assert_pixel_eq(&alpha, 0, 1, [0, 0, 0, 0]);
    assert_pixel_eq(&alpha, 1, 1, [50, 38, 25, 64]);
}

#[test]
fn svg_rasterizes_shapes_alpha_and_viewbox() {
    let basic = decode_bytes(SVG_BASIC).expect("decode SVG");
    assert_eq!((basic.width, basic.height), (4, 4));
    assert_pixel_eq(&basic, 0, 0, bgra(255, 0, 0));
    assert_pixel_eq(&basic, 3, 0, bgra(0, 255, 0));
    assert_pixel_eq(&basic, 0, 3, bgra(0, 0, 255));
    assert_pixel_eq(&basic, 3, 3, bgra(255, 255, 0));

    let alpha = decode_bytes(SVG_ALPHA).expect("decode transparent SVG");
    assert_eq!((alpha.width, alpha.height), (2, 2));
    let translucent = pixel(&alpha, 0, 0);
    assert!(
        translucent[0] > 120 && translucent[0] < 136,
        "SVG 50% blue premultiplied: {translucent:?}"
    );
    assert_eq!(translucent[1], 0);
    assert_eq!(translucent[2], 0);
    assert!(
        translucent[3] > 120 && translucent[3] < 136,
        "SVG 50% blue alpha: {translucent:?}"
    );
    assert_eq!(translucent, pixel(&alpha, 1, 1));

    let viewbox = decode_bytes(SVG_VIEWBOX).expect("decode viewBox SVG");
    assert_eq!((viewbox.width, viewbox.height), (6, 4));
    assert_pixel_eq(&viewbox, 0, 0, bgra(255, 0, 0));
    assert_pixel_eq(&viewbox, 2, 0, bgra(255, 0, 0));
    assert_pixel_eq(&viewbox, 3, 0, bgra(0, 255, 0));
    assert_pixel_eq(&viewbox, 5, 0, bgra(0, 255, 0));
    assert_pixel_eq(&viewbox, 0, 3, bgra(0, 0, 255));
    assert_pixel_eq(&viewbox, 5, 3, bgra(255, 255, 0));

    let mut with_bom_and_prolog = b"\xEF\xBB\xBF<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n".to_vec();
    with_bom_and_prolog.extend_from_slice(SVG_BASIC);
    let parsed = decode_bytes(&with_bom_and_prolog).expect("SVG with BOM and XML prolog");
    assert_eq!((parsed.width, parsed.height), (4, 4));
}

#[test]
fn truncated_prefixes_never_panic() {
    let fixtures: [(&str, &[u8]); 29] = [
        ("jpeg_rgb", JPEG_RGB),
        ("jpeg_gray", JPEG_GRAY),
        ("jpeg_progressive", JPEG_PROGRESSIVE),
        ("jpeg_orient6", JPEG_ORIENT6),
        ("png_rgb", PNG_RGB),
        ("png_rgba", PNG_RGBA),
        ("png_palette", PNG_PALETTE),
        ("png_gray_alpha", PNG_GRAY_ALPHA),
        ("png_rgb16", PNG_RGB16),
        ("png_orient6", PNG_ORIENT6),
        ("tiff_rgb", TIFF_RGB),
        ("tiff_rgba", TIFF_RGBA),
        ("tiff_rgb16", TIFF_RGB16),
        ("tiff_orient6", TIFF_ORIENT6),
        ("bmp_rgb24", BMP_RGB24),
        ("bmp_topdown", BMP_TOPDOWN),
        ("webp_lossy", WEBP_LOSSY),
        ("webp_lossless", WEBP_LOSSLESS),
        ("webp_rgba", WEBP_RGBA),
        ("webp_orient6", WEBP_ORIENT6),
        ("webp_linear_icc", WEBP_LINEAR_ICC),
        ("gif_rgb", GIF_RGB),
        ("gif_rgba", GIF_RGBA),
        ("ico_multi", ICO_MULTI),
        ("ico_png", ICO_PNG),
        ("ico_bmp_alpha", ICO_BMP_ALPHA),
        ("svg_basic", SVG_BASIC),
        ("svg_alpha", SVG_ALPHA),
        ("svg_viewbox", SVG_VIEWBOX),
    ];
    for (name, data) in fixtures {
        for end in 0..data.len() {
            if let Ok(img) = decode_bytes(&data[..end]) {
                assert_eq!(
                    img.data.len(),
                    img.width as usize * img.height as usize * 4,
                    "{name} prefix {end} produced inconsistent output"
                );
            }
        }
    }
}

#[test]
fn mutated_fixtures_never_panic() {
    let fixtures: [(&str, &[u8]); 24] = [
        ("jpeg_rgb", JPEG_RGB),
        ("jpeg_progressive", JPEG_PROGRESSIVE),
        ("png_rgba", PNG_RGBA),
        ("png_palette", PNG_PALETTE),
        ("png_rgb16", PNG_RGB16),
        ("tiff_rgb", TIFF_RGB),
        ("tiff_rgba", TIFF_RGBA),
        ("tiff_orient6", TIFF_ORIENT6),
        ("bmp_rgb24", BMP_RGB24),
        ("bmp_rgb32", BMP_RGB32),
        ("webp_lossy", WEBP_LOSSY),
        ("webp_lossless", WEBP_LOSSLESS),
        ("webp_rgba", WEBP_RGBA),
        ("webp_orient6", WEBP_ORIENT6),
        ("webp_linear_icc", WEBP_LINEAR_ICC),
        ("gif_rgb", GIF_RGB),
        ("gif_rgba", GIF_RGBA),
        ("ico_multi", ICO_MULTI),
        ("ico_png", ICO_PNG),
        ("ico_bmp_alpha", ICO_BMP_ALPHA),
        ("svg_basic", SVG_BASIC),
        ("svg_alpha", SVG_ALPHA),
        ("svg_viewbox", SVG_VIEWBOX),
        ("svg_too_large", SVG_TOO_LARGE),
    ];
    let mut state: u32 = 0x1234_5678;
    for (name, data) in fixtures {
        for _ in 0..64 {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            let mut mutated = data.to_vec();
            let position = (state as usize) % mutated.len();
            let mask = ((state >> 8) as u8) | 1;
            mutated[position] ^= mask;
            if let Ok(img) = decode_bytes(&mutated) {
                assert_eq!(
                    img.data.len(),
                    img.width as usize * img.height as usize * 4,
                    "{name} mutation at {position} produced inconsistent output"
                );
            }
        }
    }
}

#[test]
fn decode_file_loads_fixtures_and_reports_missing_files() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures");
    let img = decode_file(&dir.join("png_rgb.png")).expect("decode fixture file");
    assert_eq!((img.width, img.height), (2, 2));
    assert_pixel_eq(&img, 0, 0, [0, 0, 255, 255]);

    let jpeg = decode_file(&dir.join("jpeg_orient6.jpg")).expect("decode JPEG file");
    assert_eq!((jpeg.width, jpeg.height), (2, 3));

    let webp = decode_file(&dir.join("webp_lossless.webp")).expect("decode WebP file");
    assert_eq!((webp.width, webp.height), (4, 4));
    assert_pixel_eq(&webp, 0, 0, bgra(255, 0, 0));

    let err = decode_file(&dir.join("missing_image.png")).expect_err("missing file");
    assert!(err.contains("failed to read"), "{err}");
}
