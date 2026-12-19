use std::path::Path;

use little_exif::exif_tag::ExifTag;
use little_exif::filetype::FileExtension;
use little_exif::ifd::ExifTagGroup;
use little_exif::metadata::Metadata;
use serde_json::{Map, Value};

use crate::error::Error;
use crate::exif_tags;
use crate::format::ImageFormat;
use crate::jpeg;
use crate::merge;
use crate::meta;
use crate::png;
use crate::webp;

/// Tag code of `UserComment`, the on-disk carrier of `custom` on JPEG/WebP.
const USER_COMMENT_CODE: u16 = 0x9286;

/// Character-code prefix of a `UserComment` payload holding JSON.
const USER_COMMENT_ASCII_PREFIX: &[u8] = b"ASCII\0\0\0";

/// The result of a `--set`/`--wipe` computation, before it is written
/// anywhere. `changed == false` means the result is byte-identical to the
/// source, so an in-place write can be skipped.
pub struct WriteOutcome {
    pub bytes: Vec<u8>,
    pub changed: bool,
    /// Unknown EXIF tags the encoder dropped while producing `bytes`
    /// (0 when EXIF was not rewritten, and for `--wipe`).
    pub unknown_tags: usize,
}

/// Compute the `--set` result: deep-merge the pre-parsed payloads in order
/// onto the file's current metadata, and encode the difference.
pub fn apply_set(source: &[u8], format: ImageFormat, payloads: &[merge::SetPayload]) -> Result<WriteOutcome, Error> {
    if format == ImageFormat::Tiff {
        return Err(Error::runtime("TIFF files are read-only: metadata writing is not supported for TIFF"));
    }
    let current = meta::read_metadata(source, format)?;
    let mut merged_exif = current.exif.clone();
    let mut merged_custom = current.custom.clone();
    for payload in payloads {
        match &payload.exif {
            None => {}
            Some(merge::SetSection::Clear) => merged_exif.clear(),
            Some(merge::SetSection::Merge(map)) => merge::deep_merge(&mut merged_exif, map),
        }
        match &payload.custom {
            None => {}
            Some(merge::SetSection::Clear) => merged_custom = Some(Map::new()),
            Some(merge::SetSection::Merge(map)) => merge::deep_merge(merged_custom.get_or_insert_with(Map::new), map),
        }
    }

    // Minimal diff: only added/changed keys are (re)written, so untouched tags
    // pass through the encoder exactly as they were.
    let mut deletes: Vec<(u16, ExifTagGroup)> = Vec::new();
    for key in current.exif.keys() {
        if !merged_exif.contains_key(key) {
            let Some((code, group)) = current.codes.get(key) else { continue };
            deletes.push((*code, *group));
        }
    }
    let mut sets: Vec<ExifTag> = Vec::new();
    for (key, value) in &merged_exif {
        if current.exif.get(key) == Some(value) {
            continue;
        }
        sets.push(build_tag(key, value)?);
    }
    let custom_changed = merged_custom != current.custom;

    if sets.is_empty() && deletes.is_empty() && !custom_changed {
        return Ok(WriteOutcome { bytes: source.to_vec(), changed: false, unknown_tags: 0 });
    }

    let mut result = source.to_vec();
    let mut dropped_unknown = 0usize;
    match format {
        ImageFormat::Png => {
            // The encoder drops UserComment on a PNG rewrite, so whenever
            // EXIF is rewritten the tag is re-added explicitly: from the
            // merged custom value when the user changed it, otherwise from
            // its raw on-disk payload. Converted payloads (workflows and
            // other configs) therefore survive unrelated edits intact and
            // are only removed by explicitly clearing/deleting `custom`.
            let rewriting = !sets.is_empty() || !deletes.is_empty();
            let current_uc = current.custom.as_ref().and_then(|custom| custom.get("UserComment"));
            let merged_uc = merged_custom.as_ref().and_then(|custom| custom.get("UserComment"));
            if merged_uc != current_uc {
                match merged_uc {
                    Some(value) => sets.push(ExifTag::UserComment(user_comment_payload(value)?)),
                    None => deletes.push((USER_COMMENT_CODE, ExifTagGroup::EXIF)),
                }
            } else if rewriting && let Some(raw) = &current.user_comment_raw {
                sets.push(ExifTag::UserComment(raw.clone()));
            }
            if !sets.is_empty() || !deletes.is_empty() {
                dropped_unknown = current.unknown_tags;
                run_little_exif(&mut result, format, sets, deletes, current.has_exif)?;
            }
            if custom_changed {
                result = apply_png_custom(&result, merged_custom.as_ref())?;
            }
        }
        ImageFormat::Tiff => return Err(Error::runtime("TIFF files are read-only: metadata writing is not supported for TIFF")),
        ImageFormat::Jpeg | ImageFormat::Webp => {
            if custom_changed {
                apply_jpeg_custom(&mut sets, &mut deletes, merged_custom.as_ref())?;
            }
            dropped_unknown = current.unknown_tags;
            run_little_exif(&mut result, format, sets, deletes, current.has_exif)?;
        }
    }
    Ok(WriteOutcome { bytes: result, changed: true, unknown_tags: dropped_unknown })
}

/// Compute the `--wipe` result: remove every standard EXIF tag, every custom
/// key, the ICC profile, and any other ancillary chunk or segment.
pub fn apply_wipe(source: &[u8], format: ImageFormat) -> Result<WriteOutcome, Error> {
    let result = match format {
        ImageFormat::Png => png::wipe(source)?,
        ImageFormat::Jpeg => jpeg::wipe(source)?,
        ImageFormat::Webp => webp::wipe(source)?,
        ImageFormat::Tiff => return Err(Error::runtime("TIFF files are read-only: metadata writing is not supported for TIFF")),
    };
    let changed = result != source;
    Ok(WriteOutcome { bytes: result, changed, unknown_tags: 0 })
}

pub fn build_tag(name: &str, value: &Value) -> Result<ExifTag, Error> {
    if name == "UserComment" {
        return Err(Error::runtime("exif tag 'UserComment' is reserved for custom keys; put free-text notes under 'custom'"));
    }
    let Some(spec) = exif_tags::lookup(name) else {
        return Err(Error::runtime(format!("unknown exif tag '{name}' (arbitrary keys belong under 'custom')")));
    };
    if !spec.settable {
        return Err(Error::runtime(format!("exif tag '{name}' cannot be set explicitly")));
    }
    exif_tags::build(name, value)
}

/// Rewrite the PNG text-chunk set from the merged `custom` section (which
/// may hold `PngText` and `UserComment`; the latter is synced through the
/// EXIF tag by the caller), or drop every text chunk when it is empty.
fn apply_png_custom(result: &[u8], merged: Option<&Map<String, Value>>) -> Result<Vec<u8>, Error> {
    let mut desired: Vec<(String, String)> = Vec::new();
    if let Some(custom) = merged {
        for key in custom.keys() {
            if key != "PngText" && key != "UserComment" {
                return Err(Error::runtime(format!("unknown custom key '{key}' for PNG files (only 'PngText' and 'UserComment' are supported)")));
            }
        }
        if let Some(png_text) = custom.get("PngText") {
            let Value::Object(map) = png_text else {
                return Err(Error::runtime("custom 'PngText' must be an object of keyword/value pairs"));
            };
            for (keyword, value) in map {
                desired.push((keyword.clone(), custom_text(value)?));
            }
        }
    }
    png::set_text_chunks(result, &desired)
}

/// The on-disk text of one custom value: strings as-is, anything else as
/// canonical compact JSON.
fn custom_text(value: &Value) -> Result<String, Error> {
    match value {
        Value::String(text) => Ok(text.clone()),
        _ => merge::serialize_canonical(value),
    }
}

/// Translate a custom-section change into a `UserComment` set/delete so it can
/// ride the same `little_exif` pipeline as standard tags. Only `UserComment`
/// may appear under `custom` here; structured values serialize to canonical
/// JSON (ASCII-escaped), plain strings are written as-is.
fn apply_jpeg_custom(sets: &mut Vec<ExifTag>, deletes: &mut Vec<(u16, ExifTagGroup)>, merged: Option<&Map<String, Value>>) -> Result<(), Error> {
    let value = match merged {
        None => None,
        Some(custom) => {
            for key in custom.keys() {
                if key != "UserComment" {
                    return Err(Error::runtime(format!("unknown custom key '{key}' for JPEG/WebP files (only 'UserComment' is supported)")));
                }
            }
            custom.get("UserComment")
        }
    };
    let Some(value) = value else {
        deletes.push((USER_COMMENT_CODE, ExifTagGroup::EXIF));
        return Ok(());
    };
    sets.push(ExifTag::UserComment(user_comment_payload(value)?));
    Ok(())
}

/// Serialize a `custom.UserComment` value to its on-disk payload: plain
/// strings as-is (ASCII only), structured values as canonical JSON,
/// ASCII-escaped; either way behind the standard character-code prefix.
fn user_comment_payload(value: &Value) -> Result<Vec<u8>, Error> {
    let text = match value {
        Value::String(text) => {
            if !text.is_ascii() {
                return Err(Error::runtime("custom 'UserComment' string must be ASCII (use \\uXXXX escapes for other characters)"));
            }
            if text.as_bytes().contains(&0) {
                return Err(Error::runtime("custom 'UserComment' string must not contain NUL bytes"));
            }
            text.clone()
        }
        _ => merge::ascii_escape(&merge::serialize_canonical(value)?),
    };
    let mut payload = Vec::from(USER_COMMENT_ASCII_PREFIX);
    payload.extend_from_slice(text.as_bytes());
    Ok(payload)
}

/// Apply tag sets/deletes through `little_exif`, preserving every tag that is
/// not mentioned. Files without an EXIF segment start from empty metadata;
/// files whose existing EXIF cannot be decoded are refused rather than
/// clobbered.
fn run_little_exif(buffer: &mut Vec<u8>, format: ImageFormat, sets: Vec<ExifTag>, deletes: Vec<(u16, ExifTagGroup)>, has_exif: bool) -> Result<(), Error> {
    let file_type = match format {
        ImageFormat::Png => FileExtension::PNG { as_zTXt_chunk: true },
        ImageFormat::Jpeg => FileExtension::JPEG,
        ImageFormat::Webp => FileExtension::WEBP,
        ImageFormat::Tiff => return Err(Error::runtime("TIFF files are read-only: metadata writing is not supported for TIFF")),
    };
    // A non-EXIF APP1 segment (usually XMP) ahead of the EXIF segment makes
    // little_exif misparse the file; strip such segments for the rewrite and
    // splice them back afterwards so they survive untouched.
    let mut dropped_app1: Vec<Vec<u8>> = Vec::new();
    if format == ImageFormat::Jpeg {
        let (stripped, segments) = jpeg::split_pre_exif_app1(buffer)?;
        dropped_app1 = segments;
        *buffer = stripped.into_owned();
    }
    let mut metadata = match Metadata::new_from_vec(buffer, file_type) {
        Ok(metadata) => metadata,
        Err(_) if !has_exif => Metadata::new(),
        Err(err) => return Err(Error::runtime(format!("cannot decode existing EXIF metadata: {err}"))),
    };
    if format == ImageFormat::Webp {
        // Pre-strip our own way (see `webp::strip_exif`) and promote simple
        // files ourselves, so `little_exif` only ever runs its sound insert
        // path on an extended, EXIF-less buffer.
        *buffer = webp::promote(&webp::strip_exif(buffer)?)?;
    }
    for (code, group) in deletes {
        metadata.remove_tag_by_hex_group(code, group);
    }
    for tag in sets {
        metadata.set_tag(tag);
    }
    metadata.write_to_vec(buffer, file_type).map_err(|err| Error::runtime(format!("cannot encode EXIF metadata: {err}")))?;
    if !dropped_app1.is_empty() {
        *buffer = jpeg::insert_before_exif_app1(buffer, &dropped_app1)?;
    }
    Ok(())
}

/// Post-write verification (`03-business-logic.md`): the image-data bytes of
/// the result must equal the source's. Runs before the result becomes visible
/// anywhere; a mismatch leaves every destination untouched.
pub fn verify(source: &[u8], result: &[u8], format: ImageFormat) -> Result<(), Error> {
    let before = image_data(source, format)?;
    let after = image_data(result, format).map_err(|_| Error::runtime("post-write verification failed: cannot locate image data in the write result"))?;
    if before != after {
        return Err(Error::runtime("post-write verification failed: image data changed"));
    }
    Ok(())
}

fn image_data(bytes: &[u8], format: ImageFormat) -> Result<Vec<u8>, Error> {
    let data = match format {
        ImageFormat::Png => png::image_data(bytes)?,
        ImageFormat::Jpeg => jpeg::image_data(bytes)?,
        ImageFormat::Webp => webp::image_data(bytes)?,
        ImageFormat::Tiff => return Err(Error::runtime("TIFF files are read-only")),
    };
    if data.is_empty() {
        return Err(Error::runtime("post-write verification failed: image data missing"));
    }
    Ok(data)
}

/// Copy `path` to `<path>.bak`. Fails closed: when the copy cannot be made,
/// callers abort the write so a requested backup is never silently skipped.
pub fn backup_file(path: &Path) -> Result<(), Error> {
    let mut backup_path = path.as_os_str().to_os_string();
    backup_path.push(".bak");
    let backup_path = std::path::PathBuf::from(backup_path);
    std::fs::copy(path, &backup_path).map_err(|err| Error::runtime(format!("cannot create backup '{}': {err}", backup_path.display())))?;
    Ok(())
}

/// Write bytes to `dest` atomically: a temp file in the same directory,
/// then a rename over the destination. The destination is never left
/// partially written. A symlinked destination is resolved first, so the
/// rename replaces the link's target file and the link itself survives.
pub fn write_atomic(dest: &Path, bytes: &[u8]) -> Result<(), Error> {
    let resolved = resolve_symlink(dest);
    let dest = resolved.as_path();
    let parent = dest.parent().filter(|dir| !dir.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."));
    let pid = std::process::id();
    let mut last_err: Option<std::io::Error> = None;
    for attempt in 0..100u32 {
        let temp = parent.join(format!(".ime-{pid}-{attempt}.tmp"));
        let mut file = match std::fs::OpenOptions::new().write(true).create_new(true).open(&temp) {
            // The rename replaces the destination inode, so carry the
            // existing file's permissions over to the temp file first:
            // rewriting must not silently widen or narrow access to it.
            Ok(file) => {
                if let Ok(metadata) = std::fs::metadata(dest) {
                    let _ = file.set_permissions(metadata.permissions());
                }
                file
            }
            Err(err) => {
                // Name taken (or a real failure like a missing directory):
                // remember it so exhaustion reports the actual cause.
                last_err = Some(err);
                continue;
            }
        };
        let outcome = (|| -> Result<(), Error> {
            use std::io::Write as _;
            file.write_all(bytes).map_err(|err| Error::runtime(format!("cannot write to '{}': {err}", dest.display())))?;
            drop(file);
            replace(&temp, dest)?;
            Ok(())
        })();
        if outcome.is_err() {
            let _ = std::fs::remove_file(&temp);
        }
        return outcome;
    }
    match last_err {
        Some(err) => Err(Error::runtime(format!("cannot write to '{}': {err}", dest.display()))),
        None => Err(Error::runtime(format!("cannot write to '{}': no free temporary name", dest.display()))),
    }
}

/// Follow a symlink chain at `dest` to the file it ultimately points at,
/// resolving relative targets against their link's directory. Returns `dest`
/// unchanged when it is not a symlink or a link cannot be read.
fn resolve_symlink(dest: &Path) -> std::path::PathBuf {
    let mut current = dest.to_path_buf();
    for _ in 0..40 {
        let Ok(metadata) = std::fs::symlink_metadata(&current) else { break };
        if !metadata.file_type().is_symlink() {
            break;
        }
        let Ok(target) = std::fs::read_link(&current) else { break };
        current = if target.is_absolute() {
            target
        } else {
            match current.parent() {
                Some(parent) => parent.join(&target),
                None => target,
            }
        };
    }
    current
}

/// Move `temp` over `dest`, replacing it atomically on every platform:
/// Unix `rename` replaces the destination, and `std::fs::rename` does too
/// on Windows (`MoveFileExW` / `SetFileInformationByHandle` replace an
/// existing file). Removing `dest` by hand first would only open a window
/// where a failed rename loses the original file entirely.
fn replace(temp: &Path, dest: &Path) -> Result<(), Error> {
    std::fs::rename(temp, dest).map_err(|err| Error::runtime(format!("cannot write to '{}': {err}", dest.display())))
}

/// Write bytes to stdout in one go, mapping failures (including a closed
/// pipe) to a runtime error instead of panicking.
pub fn write_stdout(bytes: &[u8]) -> Result<(), Error> {
    use std::io::Write as _;
    let stdout = std::io::stdout();
    let mut handle = stdout.lock();
    handle.write_all(bytes).map_err(|err| Error::runtime(format!("cannot write to stdout: {err}")))?;
    handle.flush().map_err(|err| Error::runtime(format!("cannot write to stdout: {err}")))
}
