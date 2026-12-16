use crate::error::Error;

/// Markers without a length field: TEM, RST0-RST7, SOI, EOI.
fn is_standalone(code: u8) -> bool {
    code == 0x01 || (0xD0..=0xD9).contains(&code)
}

fn check_signature(bytes: &[u8]) -> Result<(), Error> {
    if bytes.len() >= 2 && bytes[0] == 0xFF && bytes[1] == 0xD8 { Ok(()) } else { Err(Error::runtime("corrupt JPEG file: bad signature")) }
}

/// Read one marker starting at `pos` (which must point at `0xFF`, possibly
/// preceded by fill bytes). Returns `(code, marker_start, header_end)` where
/// `header_end` is past the marker for standalone markers and past the length
/// field otherwise.
fn read_marker(bytes: &[u8], mut pos: usize) -> Result<(u8, usize, usize), Error> {
    if bytes.get(pos) != Some(&0xFF) {
        return Err(Error::runtime("corrupt JPEG file: expected marker"));
    }
    while bytes.get(pos) == Some(&0xFF) {
        pos += 1;
    }
    let code = *bytes.get(pos).ok_or_else(|| Error::runtime("corrupt JPEG file: truncated marker"))?;
    if code == 0x00 {
        return Err(Error::runtime("corrupt JPEG file: unexpected stuffed byte outside scan data"));
    }
    let marker_start = pos - 1;
    let header_end = pos + 1;
    if is_standalone(code) {
        return Ok((code, marker_start, header_end));
    }
    let len_bytes = bytes.get(header_end..header_end + 2).ok_or_else(|| Error::runtime("corrupt JPEG file: truncated segment header"))?;
    let length = u16::from_be_bytes([len_bytes[0], len_bytes[1]]) as usize;
    if length < 2 {
        return Err(Error::runtime("corrupt JPEG file: invalid segment length"));
    }
    let segment_end = header_end.checked_add(length).ok_or_else(|| Error::runtime("corrupt JPEG file: segment length overflows"))?;
    if segment_end > bytes.len() {
        return Err(Error::runtime("corrupt JPEG file: truncated segment"));
    }
    Ok((code, marker_start, segment_end))
}

/// Find `(scan_start, eoi_start)`: the SOS marker and the EOI marker ending
/// the scan data. Byte-stuffed `FF 00` pairs inside the scan are data, not markers.
pub fn scan_range(bytes: &[u8]) -> Result<(usize, usize), Error> {
    check_signature(bytes)?;
    let mut pos = 2;
    let sos = loop {
        let (code, marker_start, header_end) = read_marker(bytes, pos)?;
        if code == 0xDA {
            break marker_start;
        }
        if code == 0xD9 {
            return Err(Error::runtime("corrupt JPEG file: EOI before SOS"));
        }
        pos = header_end;
    };
    // Skip the SOS segment header to reach raw scan data.
    let (_, _, scan_start) = read_marker(bytes, sos)?;
    let mut i = scan_start;
    while i + 1 < bytes.len() {
        if bytes[i] == 0xFF {
            match bytes[i + 1] {
                0x00 => i += 2,
                0xD9 => return Ok((sos, i)),
                _ => i += 1,
            }
        } else {
            i += 1;
        }
    }
    Err(Error::runtime("corrupt JPEG file: missing EOI"))
}

/// Copy the file dropping every `APP1` segment that is not EXIF (its payload
/// does not start with `Exif\0\0` — XMP packets are the common case) when it
/// appears before the EXIF segment. Parsers handed the raw file can mistake
/// such a segment for the EXIF segment and fail outright. Scanning stops at
/// the EXIF segment; everything from there on is copied verbatim.
pub fn drop_pre_exif_app1(bytes: &[u8]) -> Result<std::borrow::Cow<'_, [u8]>, Error> {
    Ok(split_pre_exif_app1(bytes)?.0)
}

/// Result of [`split_pre_exif_app1`]: the filtered bytes plus the dropped
/// segments' raw bytes, in order.
pub type PreExifSplit<'a> = (std::borrow::Cow<'a, [u8]>, Vec<Vec<u8>>);

/// Like [`drop_pre_exif_app1`], but also returns the dropped segments'
/// raw bytes in order, so a rewrite can splice them back in afterwards.
pub fn split_pre_exif_app1(bytes: &[u8]) -> Result<PreExifSplit<'_>, Error> {
    check_signature(bytes)?;
    let mut out: Option<Vec<u8>> = None;
    let mut dropped: Vec<Vec<u8>> = Vec::new();
    let mut pos = 2;
    loop {
        let (code, marker_start, header_end) = read_marker(bytes, pos)?;
        if code == 0xDA {
            return Ok((
                match out {
                    Some(mut out) => {
                        out.extend_from_slice(&bytes[marker_start..]);
                        std::borrow::Cow::Owned(out)
                    }
                    None => std::borrow::Cow::Borrowed(bytes),
                },
                dropped,
            ));
        }
        if code == 0xD9 {
            return Ok((
                match out {
                    Some(mut out) => {
                        out.extend_from_slice(&bytes[marker_start..header_end]);
                        std::borrow::Cow::Owned(out)
                    }
                    None => std::borrow::Cow::Borrowed(bytes),
                },
                dropped,
            ));
        }
        if code == 0xE1 && bytes[marker_start + 4..header_end].starts_with(b"Exif\0\0") {
            return Ok((
                match out {
                    Some(mut out) => {
                        out.extend_from_slice(&bytes[marker_start..]);
                        std::borrow::Cow::Owned(out)
                    }
                    None => std::borrow::Cow::Borrowed(bytes),
                },
                dropped,
            ));
        }
        if code == 0xE1 {
            dropped.push(bytes[marker_start..header_end].to_vec());
            out.get_or_insert_with(|| bytes[..marker_start].to_vec());
        } else if let Some(out) = &mut out {
            out.extend_from_slice(&bytes[marker_start..header_end]);
        }
        pos = header_end;
    }
}

/// Splice raw segments in immediately before the EXIF `APP1` segment, or
/// before the `SOS`/`EOI` marker when there is no EXIF segment.
pub fn insert_before_exif_app1(bytes: &[u8], segments: &[Vec<u8>]) -> Result<Vec<u8>, Error> {
    check_signature(bytes)?;
    let mut pos = 2;
    loop {
        let (code, marker_start, header_end) = read_marker(bytes, pos)?;
        let is_exif = code == 0xE1 && bytes[marker_start + 4..header_end].starts_with(b"Exif\0\0");
        if is_exif || code == 0xDA || code == 0xD9 {
            let mut out = bytes[..marker_start].to_vec();
            for segment in segments {
                out.extend_from_slice(segment);
            }
            out.extend_from_slice(&bytes[marker_start..]);
            return Ok(out);
        }
        pos = header_end;
    }
}

/// Remove every `APPn`/`COM` segment plus any bytes after `EOI`. All other
/// segments and the scan data are preserved byte-for-byte.
pub fn wipe(bytes: &[u8]) -> Result<Vec<u8>, Error> {
    check_signature(bytes)?;
    let mut out = vec![0xFF, 0xD8];
    let mut pos = 2;
    loop {
        let (code, marker_start, header_end) = read_marker(bytes, pos)?;
        if code == 0xDA {
            let (sos, eoi) = scan_range(bytes)?;
            debug_assert_eq!(sos, marker_start);
            out.extend_from_slice(&bytes[sos..eoi + 2]);
            return Ok(out);
        }
        if code == 0xD9 {
            out.extend_from_slice(&bytes[marker_start..header_end]);
            return Ok(out);
        }
        let is_metadata = (0xE0..=0xEF).contains(&code) || code == 0xFE;
        if !is_metadata {
            out.extend_from_slice(&bytes[marker_start..header_end]);
        }
        pos = header_end;
    }
}

/// The image-data bytes covered by post-write verification: everything from
/// the first SOS marker up to (not including) EOI.
pub fn image_data(bytes: &[u8]) -> Result<Vec<u8>, Error> {
    let (sos, eoi) = scan_range(bytes)?;
    Ok(bytes[sos..eoi].to_vec())
}
