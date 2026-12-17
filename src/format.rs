/// Image formats supported by `ime`, identified by magic bytes only, never by
/// file extension (see `03-business-logic.md`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageFormat {
    Png,
    Jpeg,
    Webp,
}

impl ImageFormat {
    /// Short lowercase name used in JSON output (`png`, `jpeg`, `webp`).
    pub fn name(self) -> &'static str {
        match self {
            ImageFormat::Png => "png",
            ImageFormat::Jpeg => "jpeg",
            ImageFormat::Webp => "webp",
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

/// Detect the image format from the leading bytes. Returns `None` when the
/// magic bytes do not match PNG, JPEG, or WebP.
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
    None
}
