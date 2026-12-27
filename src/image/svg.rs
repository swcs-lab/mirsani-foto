//! SVG rasterization via `resvg`/`usvg`: static vector graphics rendered at
//! their intrinsic size to premultiplied BGRA8, preserving transparency.
//! Text uses lazily loaded system fonts; embedded data-URI images are allowed,
//! while external file references are ignored.

use super::{alloc_zeroed, pack_premultiplied_rgba_to_bgra, validate_dimensions};
use crate::model::ImageBuffer;
use resvg::tiny_skia;
use resvg::usvg;

/// Returns `true` when the bytes look like an SVG/XML document rather than
/// another supported binary format.
pub fn looks_like(bytes: &[u8]) -> bool {
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    let Some(start) = bytes.iter().position(|byte| !byte.is_ascii_whitespace()) else {
        return false;
    };
    let rest = &bytes[start..];
    [
        b"<svg".as_slice(),
        b"<?xml".as_slice(),
        b"<!doctype svg".as_slice(),
        b"<!--".as_slice(),
    ]
    .iter()
    .any(|prefix| {
        rest.get(..prefix.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
    })
}

pub fn decode(bytes: &[u8]) -> Result<ImageBuffer, String> {
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    let image_href = usvg::ImageHrefResolver {
        resolve_data: usvg::ImageHrefResolver::default_data_resolver(),
        resolve_string: Box::new(|_, _, _| None),
    };
    let font_resolver = usvg::FontdbResolver::system();
    let resolvers = usvg::Resolvers {
        image_href,
        font: &font_resolver,
    };
    let options = usvg::Options::default();
    let tree = usvg::Tree::from_data(bytes, &options, &resolvers)
        .map_err(|err| format!("SVG parse error: {err}"))?;

    let size = tree.size().to_int_size();
    let (width, height) = validate_dimensions(u64::from(size.width()), u64::from(size.height()))?;
    let required = (width as usize)
        .checked_mul(height as usize)
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or_else(|| "SVG output buffer size overflow".to_string())?;
    let mut rgba = alloc_zeroed(required)?;
    let mut pixmap = tiny_skia::PixmapMut::from_bytes(&mut rgba, width, height)
        .ok_or_else(|| "SVG pixmap size is invalid".to_string())?;
    resvg::render(&tree, tiny_skia::Transform::default(), &mut pixmap);
    drop(pixmap);

    let buffer = pack_premultiplied_rgba_to_bgra(&rgba, width, height)?;
    Ok(ImageBuffer::new(width, height, buffer))
}
