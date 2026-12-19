//! Library core of `ime` (Image Metadata Editor).
//!
//! The CLI binary (`src/main.rs`), the MCP server (`mcp`), the TUI, and the
//! Python module (`python`, behind the `python-module` feature) all sit on
//! top of the same format parsers and write pipeline exposed here.

pub mod batch;
pub mod error;
pub mod exif_tags;
pub mod exif_write;
pub mod format;
pub mod jpeg;
pub mod mcp;
pub mod merge;
pub mod meta;
pub mod png;
#[cfg(feature = "python-module")]
mod python;
pub mod tui;
pub(crate) mod tui_tree;
pub(crate) mod tui_ui;
pub mod webp;
pub mod write;

use std::path::Path;

use error::Error;

/// Build the `--info` document for one image from its bytes.
pub fn info_value(path: &str, bytes: &[u8]) -> Result<serde_json::Value, Error> {
    let detected = format::detect(bytes).ok_or_else(|| Error::runtime(format!("unsupported image format in '{path}': expected PNG, JPEG, WebP, or TIFF (detected by magic bytes)")))?;
    let metadata = meta::read_metadata(bytes, detected)?;
    let animated = detected == format::ImageFormat::Png && png::parse(bytes).is_ok_and(|chunks| png::is_animated(&chunks));
    let dimensions = format::dimensions(bytes, detected);
    let custom_key_count = metadata.custom.as_ref().map_or(0, |custom| custom.len());
    Ok(serde_json::json!({
        "path": path,
        "format": detected.name(),
        "size_bytes": bytes.len(),
        "width": dimensions.map(|(width, _)| width),
        "height": dimensions.map(|(_, height)| height),
        "animated": animated,
        "has_exif": metadata.has_exif,
        "exif_tag_count": metadata.exif.len(),
        "has_custom": custom_key_count > 0,
        "custom_key_count": custom_key_count,
        "unknown_tag_count": metadata.unknown_tags,
    }))
}

fn read_and_detect(path: &Path) -> Result<(Vec<u8>, format::ImageFormat), Error> {
    let bytes = std::fs::read(path).map_err(|err| Error::runtime(format!("cannot read file '{}': {err}", path.display())))?;
    let detected = format::detect(&bytes).ok_or_else(|| Error::runtime(format!("unsupported image format in '{}': expected PNG, JPEG, WebP, or TIFF (detected by magic bytes)", path.display())))?;
    Ok((bytes, detected))
}

/// Read all metadata of the image at `path` as a `{"exif": …, "custom": …}` value.
pub fn read_metadata_path(path: &Path) -> Result<serde_json::Value, Error> {
    let (bytes, detected) = read_and_detect(path)?;
    Ok(meta::read_metadata(&bytes, detected)?.to_value())
}

/// Build the `--info` document for the image at `path`.
pub fn info_path(path: &Path) -> Result<serde_json::Value, Error> {
    let bytes = std::fs::read(path).map_err(|err| Error::runtime(format!("cannot read file '{}': {err}", path.display())))?;
    info_value(&path.display().to_string(), &bytes)
}

/// Merge `payload` (a `{"exif": …, "custom": …}` object) into the metadata of
/// the image at `path`. With `dry_run`, nothing is written and the would-be
/// metadata is returned; otherwise the file is rewritten in place and a
/// `{"changed": …, "dropped_unknown_tags": …}` summary is returned.
pub fn set_metadata_path(path: &Path, payload: &serde_json::Value, dry_run: bool, backup: bool) -> Result<serde_json::Value, Error> {
    let payload_text = serde_json::to_string(payload).map_err(|err| Error::runtime(format!("cannot encode payload as JSON: {err}")))?;
    let parsed = merge::parse_set_payload(&payload_text)?;
    let (bytes, detected) = read_and_detect(path)?;
    let outcome = write::apply_set(&bytes, detected, std::slice::from_ref(&parsed))?;
    finish_write_path(path, &bytes, detected, outcome, dry_run, backup)
}

/// Remove all metadata from the image at `path`. With `dry_run`, nothing is
/// written and the would-be (empty) metadata is returned; otherwise the file
/// is rewritten in place and a change summary is returned.
pub fn wipe_metadata_path(path: &Path, dry_run: bool, backup: bool) -> Result<serde_json::Value, Error> {
    let (bytes, detected) = read_and_detect(path)?;
    let outcome = write::apply_wipe(&bytes, detected)?;
    finish_write_path(path, &bytes, detected, outcome, dry_run, backup)
}

fn finish_write_path(path: &Path, source: &[u8], detected: format::ImageFormat, outcome: write::WriteOutcome, dry_run: bool, backup: bool) -> Result<serde_json::Value, Error> {
    write::verify(source, &outcome.bytes, detected)?;
    if dry_run {
        return Ok(meta::read_metadata(&outcome.bytes, detected)?.to_value());
    }
    if outcome.changed {
        if backup {
            write::backup_file(path)?;
        }
        write::write_atomic(path, &outcome.bytes)?;
    }
    Ok(serde_json::json!({ "changed": outcome.changed, "dropped_unknown_tags": outcome.unknown_tags }))
}
