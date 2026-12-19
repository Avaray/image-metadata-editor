/// Image formats supported by `ime`, identified by magic bytes only, never by
/// file extension (see `03-business-logic.md`). TIFF is read-only: its EXIF
/// is parsed for reads, but writes are refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageFormat {
    Png,
    Jpeg,
    Webp,
    Tiff,
}

impl ImageFormat {
    /// Short lowercase name used in JSON output (`png`, `jpeg`, `webp`, `tiff`).
    pub fn name(self) -> &'static str {
        match self {
            ImageFormat::Png => "png",
            ImageFormat::Jpeg => "jpeg",
            ImageFormat::Webp => "webp",
            ImageFormat::Tiff => "tiff",
        }
    }
}

/// Read the pixel dimensions from the format header without decoding any
/// image data: PNG `IHDR`, the first JPEG start-of-frame segment, or the
/// WebP `VP8X`/`VP8L`/`VP8 ` chunk. Returns `None` when the header does not
/// carry dimensions (or is truncated).
pub fn dimensions(bytes: &[u8], format: ImageFormat) -> Option<(u32, u32)> {
    match format {
        ImageFormat::Png => {
            if bytes.len() >= 24 && bytes[12..16] == *b"IHDR" {
                let width = u32::from_be_bytes(bytes[16..20].try_into().ok()?);
                let height = u32::from_be_bytes(bytes[20..24].try_into().ok()?);
                Some((width, height))
            } else {
                None
            }
        }
        ImageFormat::Jpeg => jpeg_dimensions(bytes),
        ImageFormat::Webp => webp_dimensions(bytes),
        ImageFormat::Tiff => tiff_dimensions(bytes),
    }
}

/// Read `ImageWidth` (256) / `ImageLength` (257) from the first TIFF IFD.
/// Values may be SHORT or LONG; anything malformed yields `None`.
fn tiff_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    let little = match bytes.get(..2)? {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };
    let u16_at = |at: usize| -> Option<u16> {
        let b = bytes.get(at..at + 2)?;
        Some(if little { u16::from_le_bytes([b[0], b[1]]) } else { u16::from_be_bytes([b[0], b[1]]) })
    };
    let u32_at = |at: usize| -> Option<u32> {
        let b = bytes.get(at..at + 4)?;
        Some(if little { u32::from_le_bytes([b[0], b[1], b[2], b[3]]) } else { u32::from_be_bytes([b[0], b[1], b[2], b[3]]) })
    };
    if u16_at(2)? != 42 {
        return None;
    }
    let ifd = u32_at(4)? as usize;
    let count = u16_at(ifd)? as usize;
    let mut width = None;
    let mut height = None;
    for index in 0..count {
        let entry = ifd + 2 + index * 12;
        let tag = u16_at(entry)?;
        if tag != 256 && tag != 257 {
            continue;
        }
        // SHORT values live in the first two bytes of the value field.
        let value = match u16_at(entry + 2)? {
            3 => u32::from(u16_at(entry + 8)?),
            4 => u32_at(entry + 8)?,
            _ => continue,
        };
        if tag == 256 {
            width = Some(value);
        } else {
            height = Some(value);
        }
        if width.is_some() && height.is_some() {
            break;
        }
    }
    match (width, height) {
        (Some(width), Some(height)) if width > 0 && height > 0 => Some((width, height)),
        _ => None,
    }
}

fn jpeg_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    let mut pos = 2usize;
    while pos + 1 < bytes.len() {
        if bytes[pos] != 0xFF {
            return None;
        }
        // Skip 0xFF fill bytes before the actual marker byte.
        let mut marker_pos = pos + 1;
        while marker_pos < bytes.len() && bytes[marker_pos] == 0xFF {
            marker_pos += 1;
        }
        let marker = *bytes.get(marker_pos)?;
        match marker {
            // Standalone markers carry no length field.
            0x01 | 0xD0..=0xD8 => pos = marker_pos + 1,
            // Start of scan / end of image: no frame header follows.
            0xDA | 0xD9 => return None,
            _ => {
                let length = u16::from_be_bytes(bytes.get(marker_pos + 1..marker_pos + 3)?.try_into().ok()?) as usize;
                if length < 2 {
                    return None;
                }
                // Start-of-frame markers: 0xC0..=0xCF except DHT (0xC4),
                // JPG (0xC8), and DAC (0xCC). Payload: precision (1),
                // height (2 BE), width (2 BE).
                if (0xC0..=0xCF).contains(&marker) && ![0xC4, 0xC8, 0xCC].contains(&marker) {
                    let height = u16::from_be_bytes(bytes.get(marker_pos + 4..marker_pos + 6)?.try_into().ok()?);
                    let width = u16::from_be_bytes(bytes.get(marker_pos + 6..marker_pos + 8)?.try_into().ok()?);
                    if width > 0 && height > 0 {
                        return Some((u32::from(width), u32::from(height)));
                    }
                    return None;
                }
                pos = marker_pos + 1 + length;
            }
        }
    }
    None
}

fn webp_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    let mut pos = 12usize;
    while pos + 8 <= bytes.len() {
        let fourcc = &bytes[pos..pos + 4];
        let size = u32::from_le_bytes(bytes[pos + 4..pos + 8].try_into().ok()?) as usize;
        let payload = bytes.get(pos + 8..pos + 8 + size)?;
        match fourcc {
            b"VP8X" if payload.len() >= 10 => {
                let width = u32::from_le_bytes([payload[4], payload[5], payload[6], 0]) + 1;
                let height = u32::from_le_bytes([payload[7], payload[8], payload[9], 0]) + 1;
                return Some((width, height));
            }
            b"VP8L" if payload.len() >= 5 && payload[0] == 0x2F => {
                let bits = u32::from_le_bytes(payload[1..5].try_into().ok()?);
                return Some(((bits & 0x3FFF) + 1, ((bits >> 14) & 0x3FFF) + 1));
            }
            b"VP8 " if payload.len() >= 10 && payload[3..6] == [0x9D, 0x01, 0x2A] => {
                let width = u16::from_le_bytes(payload[6..8].try_into().ok()?) & 0x3FFF;
                let height = u16::from_le_bytes(payload[8..10].try_into().ok()?) & 0x3FFF;
                if width > 0 && height > 0 {
                    return Some((u32::from(width), u32::from(height)));
                }
                return None;
            }
            _ => pos += 8 + size + (size % 2),
        }
    }
    None
}

const PNG_SIGNATURE: [u8; 8] = [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];
const JPEG_PREFIX: [u8; 3] = [0xFF, 0xD8, 0xFF];

const TIFF_LE: [u8; 4] = [0x49, 0x49, 0x2A, 0x00];
const TIFF_BE: [u8; 4] = [0x4D, 0x4D, 0x00, 0x2A];

/// Detect the image format from the leading bytes. Returns `None` when the
/// magic bytes do not match PNG, JPEG, WebP, or TIFF.
pub fn detect(bytes: &[u8]) -> Option<ImageFormat> {
    if bytes.len() >= PNG_SIGNATURE.len() && bytes[..PNG_SIGNATURE.len()] == PNG_SIGNATURE {
        return Some(ImageFormat::Png);
    }
    if bytes.len() >= JPEG_PREFIX.len() && bytes[..JPEG_PREFIX.len()] == JPEG_PREFIX {
        return Some(ImageFormat::Jpeg);
    }
    if bytes.len() >= 12 && bytes[..4] == *b"RIFF" && bytes[8..12] == *b"WEBP" {
        return Some(ImageFormat::Webp);
    }
    if bytes.len() >= 4 && (bytes[..4] == TIFF_LE || bytes[..4] == TIFF_BE) {
        return Some(ImageFormat::Tiff);
    }
    None
}
