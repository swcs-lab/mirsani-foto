//! Minimal EXIF orientation parser (IFD0 tag `0x0112`).

/// Returns the EXIF orientation value in `1..=8`, if the TIFF/EXIF block is
/// well-formed and contains one. Malformed metadata is ignored (`None`).
///
/// Accepts either a bare TIFF header (`II*\0` / `MM\0*`) or a JPEG-style
/// `Exif\0\0` prefixed block, since PNG `eXIf` chunks and zune-jpeg strip the
/// prefix differently.
pub fn parse_orientation(data: &[u8]) -> Option<u16> {
    let tiff = data.strip_prefix(b"Exif\0\0").unwrap_or(data);
    if tiff.len() < 8 {
        return None;
    }
    let little_endian = match &tiff[..2] {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };
    if read_u16(tiff, 2, little_endian)? != 42 {
        return None;
    }
    let ifd_offset = usize::try_from(read_u32(tiff, 4, little_endian)?).ok()?;
    if ifd_offset < 8 || ifd_offset.checked_add(2)? > tiff.len() {
        return None;
    }
    let declared_entries = read_u16(tiff, ifd_offset, little_endian)? as usize;
    let available_entries = (tiff.len() - ifd_offset - 2) / 12;
    let entries = declared_entries.min(available_entries);

    for index in 0..entries {
        let entry = ifd_offset + 2 + index * 12;
        let tag = read_u16(tiff, entry, little_endian)?;
        if tag != 0x0112 {
            continue;
        }
        let value_type = read_u16(tiff, entry + 2, little_endian)?;
        let count = read_u32(tiff, entry + 4, little_endian)?;
        if count == 0 {
            return None;
        }
        let value = match value_type {
            3 => u32::from(read_u16(tiff, entry + 8, little_endian)?),
            4 => read_u32(tiff, entry + 8, little_endian)?,
            _ => return None,
        };
        let orientation = u16::try_from(value).ok()?;
        return (1..=8).contains(&orientation).then_some(orientation);
    }
    None
}

fn bytes_at<const N: usize>(data: &[u8], offset: usize) -> Option<[u8; N]> {
    let end = offset.checked_add(N)?;
    data.get(offset..end)?.try_into().ok()
}

fn read_u16(data: &[u8], offset: usize, little_endian: bool) -> Option<u16> {
    let bytes = bytes_at::<2>(data, offset)?;
    Some(if little_endian {
        u16::from_le_bytes(bytes)
    } else {
        u16::from_be_bytes(bytes)
    })
}

fn read_u32(data: &[u8], offset: usize, little_endian: bool) -> Option<u32> {
    let bytes = bytes_at::<4>(data, offset)?;
    Some(if little_endian {
        u32::from_le_bytes(bytes)
    } else {
        u32::from_be_bytes(bytes)
    })
}
