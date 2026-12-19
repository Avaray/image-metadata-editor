mod common;

use predicates::prelude::*;
use serde_json::{Value, json};

use common::{fixture, read_json, run_ime, work_copy};

fn stdout_json(output: &std::process::Output) -> Value {
    serde_json::from_slice(&output.stdout).unwrap()
}

fn backup_path(path: &std::path::Path) -> std::path::PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(".bak");
    std::path::PathBuf::from(os)
}

fn photo_names() -> [&'static str; 3] {
    ["photo.png", "photo.jpg", "photo.webp"]
}

/// The custom-section key valid for a fixture: `PngText` for PNG files,
/// `UserComment` for JPEG/WebP.
fn ck(name: &str) -> &'static str {
    if name.ends_with(".png") { "PngText" } else { "UserComment" }
}

/// Wrap an inner custom object into a full `--set` payload for the fixture's format.
fn custom_payload(name: &str, inner: &str) -> String {
    ["{\"custom\": {\"", ck(name), "\": ", inner, "}}"].concat()
}

/// Full `--set` payload with an exif object and a format-appropriate custom object.
fn set_payload(exif_inner: &str, name: &str, custom_inner: &str) -> String {
    ["{\"exif\": ", exif_inner, ", \"custom\": {\"", ck(name), "\": ", custom_inner, "}}"].concat()
}

#[test]
fn diff_shows_only_changes_and_writes_nothing() {
    let (_dir, path) = work_copy("photo.jpg");
    let shown = stdout_json(run_ime().arg(&path).arg("--set").arg(r#"{"exif": {"Make": "DiffMake", "GPSLatitude": null}}"#).arg("--diff").assert().success().get_output());
    assert_eq!(shown["changed"], true);
    assert_eq!(shown["exif"]["Make"], json!({"from": "TestMake", "to": "DiffMake"}));
    assert_eq!(shown["exif"]["GPSLatitude"]["to"], Value::Null);
    assert_eq!(shown["exif"]["GPSLatitude"]["from"], json!(["52/1", "13/1", "0/1"]));
    assert!(shown["exif"].get("Model").is_none(), "unchanged keys must not appear in a diff");
    assert_eq!(read_json(&path)["exif"]["Make"], json!("TestMake"), "--diff must not write");

    let noop = stdout_json(run_ime().arg(&path).arg("--set").arg(r#"{"exif": {"Make": "TestMake"}}"#).arg("--diff").assert().success().get_output());
    assert_eq!(noop, json!({"changed": false}));

    run_ime().arg(&path).arg("--diff").assert().failure().code(2);
    run_ime().arg(&path).arg("--set").arg(r#"{"exif": {"Make": "X"}}"#).arg("--diff").arg("--output").arg("x.jpg").assert().failure().code(2);
}

#[test]
fn backup_copies_original_before_in_place_set() {
    let (_dir, path) = work_copy("photo.jpg");
    let before = std::fs::read(&path).unwrap();
    run_ime().arg(&path).arg("--set").arg(r#"{"exif": {"Make": "BackupMake"}}"#).arg("--backup").assert().success();
    assert_eq!(std::fs::read(backup_path(&path)).unwrap(), before, ".bak must hold the pre-write bytes");
    assert_eq!(read_json(&path)["exif"]["Make"], json!("BackupMake"));

    // A no-op in-place set rewrites nothing, so it must not leave a .bak.
    let (_dir, path) = work_copy("photo.jpg");
    run_ime().arg(&path).arg("--set").arg(r#"{"exif": {"Make": "TestMake"}}"#).arg("--backup").assert().success();
    assert!(!backup_path(&path).exists(), "unchanged file must not get a .bak");
}

#[test]
fn backup_skips_dry_run_and_backs_up_existing_output() {
    let (_dir, path) = work_copy("photo.jpg");
    let before = std::fs::read(&path).unwrap();
    run_ime().arg(&path).arg("--set").arg(r#"{"exif": {"Make": "DryMake"}}"#).arg("--dry-run").arg("--backup").assert().success();
    assert_eq!(std::fs::read(&path).unwrap(), before);
    assert!(!backup_path(&path).exists(), "--dry-run must not create a .bak");

    run_ime().arg(&path).arg("--backup").assert().failure().code(2);

    // With --output, the file backed up is the overwritten destination.
    let out = path.with_extension("out.jpg");
    std::fs::write(&out, b"previous output").unwrap();
    run_ime().arg(&path).arg("--set").arg(r#"{"exif": {"Make": "OutMake"}}"#).arg("--output").arg(&out).arg("--backup").assert().success();
    assert_eq!(std::fs::read(backup_path(&out)).unwrap(), b"previous output");
    assert!(!backup_path(&path).exists(), "source is not rewritten with --output");
    assert_eq!(read_json(&path)["exif"]["Make"], json!("TestMake"));
}

#[test]
fn validate_reports_per_tag_diagnostics_without_writing() {
    let (_dir, path) = work_copy("photo.jpg");
    let before = std::fs::read(&path).unwrap();

    let ok = stdout_json(run_ime().arg(&path).arg("--set").arg(r#"{"exif": {"Make": "Fine"}}"#).arg("--validate").assert().success().get_output());
    assert_eq!(ok, json!({"valid": true, "diagnostics": []}));

    let bad = run_ime().arg(&path).arg("--set").arg(r#"{"exif": {"Orientation": "sideways", "ExposureTime": "1/0", "NoSuchTagXYZ": 1}}"#).arg("--validate").assert().failure().code(1).get_output().clone();
    let shown: Value = serde_json::from_slice(&bad.stdout).unwrap();
    assert_eq!(shown["valid"], false);
    let tagged: Vec<&str> = shown["diagnostics"].as_array().unwrap().iter().filter_map(|diagnostic| diagnostic["tag"].as_str()).collect();
    assert!(tagged.contains(&"Orientation"), "{shown:?}");
    assert!(tagged.contains(&"ExposureTime"), "{shown:?}");
    assert!(tagged.contains(&"NoSuchTagXYZ"), "{shown:?}");
    assert_eq!(std::fs::read(&path).unwrap(), before, "--validate must not write");

    run_ime().arg(&path).arg("--validate").assert().failure().code(2);
    run_ime().arg(&path).arg("--wipe").arg("--validate").assert().failure().code(2);
}

#[test]
fn set_merges_leaving_others_untouched() {
    for name in photo_names() {
        let (_dir, path) = work_copy(name);
        let before = read_json(&path);
        let payload = set_payload(r#"{"Make": "Merged"}"#, name, r#"{"added": {"deep": [1, 2]}}"#);
        run_ime().arg(&path).arg("--set").arg(payload).assert().success().code(0).stdout(predicate::str::is_empty());
        let after = read_json(&path);

        let mut expected_exif = before["exif"].as_object().unwrap().clone();
        expected_exif.insert("Make".to_string(), Value::String("Merged".to_string()));
        let mut expected_inner = before["custom"][ck(name)].as_object().unwrap().clone();
        expected_inner.insert("added".to_string(), json!({"deep": [1, 2]}));
        assert_eq!(after["exif"], Value::Object(expected_exif), "{name}: only Make may change");
        assert_eq!(after["custom"][ck(name)], Value::Object(expected_inner), "{name}: only `added` may change");
    }
}

#[test]
fn set_null_and_empty_values_delete() {
    for name in photo_names() {
        let (_dir, path) = work_copy(name);
        // All four empty spellings across the two custom shapes: PNG deletes
        // whole chunks, JPEG/WebP delete keys inside the comment document.
        let inner = if name.ends_with(".png") { r#"{"comment": null, "workflow": {}}"# } else { r#"{"rating": "", "nested": []}"# };
        let payload = set_payload(r#"{"Model": null, "ISO": "", "Orientation": {}, "Software": []}"#, name, inner);
        run_ime().arg(&path).arg("--set").arg(payload).assert().success();
        let after = read_json(&path);
        for key in ["Model", "ISO", "Orientation", "Software"] {
            assert!(!after["exif"].as_object().unwrap().contains_key(key), "{name}: exif.{key} must be deleted");
        }
        assert_eq!(after["exif"]["Make"], Value::String("TestMake".to_string()), "{name}: untouched keys stay");
        if name.ends_with(".png") {
            assert!(!after.as_object().unwrap().contains_key("custom"), "{name}: all chunks gone, section must be omitted");
        } else {
            let comment = after["custom"]["UserComment"].as_object().unwrap();
            assert!(!comment.contains_key("rating") && !comment.contains_key("nested"), "{name}: deleted keys must be gone");
            assert_eq!(comment["project"], Value::String("stage1".to_string()), "{name}: untouched keys stay");
        }
    }
}

#[test]
fn set_section_null_clears_only_that_section() {
    let (_dir, png) = work_copy("photo.png");
    run_ime().arg(&png).arg("--set").arg(r#"{"exif": null}"#).assert().success();
    let after = read_json(&png);
    assert!(!after.as_object().unwrap().contains_key("exif"), "exif section must be gone");
    assert_eq!(after["custom"]["PngText"]["comment"], Value::String("a stage1 photo".to_string()), "custom section must be untouched");

    let (_dir, webp) = work_copy("photo.webp");
    run_ime().arg(&webp).arg("--set").arg(r#"{"custom": null}"#).assert().success();
    let after = read_json(&webp);
    assert!(!after.as_object().unwrap().contains_key("custom"), "custom section must be gone");
    assert_eq!(after["exif"]["Make"], Value::String("TestMake".to_string()), "exif section must be untouched");
}

#[test]
fn set_multiple_occurrences_apply_in_order() {
    let (_dir, path) = work_copy("photo.jpg");
    run_ime().arg(&path).arg("--set").arg(r#"{"exif": {"Make": "First"}, "custom": {"UserComment": {"a": 1, "b": 1}}}"#).arg("--set").arg(r#"{"exif": {"Make": "Second"}, "custom": {"UserComment": {"b": null}}}"#).assert().success();
    let after = read_json(&path);
    assert_eq!(after["exif"]["Make"], Value::String("Second".to_string()));
    assert_eq!(after["custom"]["UserComment"]["a"], json!(1));
    assert!(!after["custom"]["UserComment"].as_object().unwrap().contains_key("b"));
}

#[test]
fn set_accepts_json5_syntax() {
    let (_dir, path) = work_copy("photo.png");
    run_ime().arg(&path).arg("--set").arg("{exif: {Make: 'Single', ISO: 200,}, custom: {PngText: {trailing: true,},},}").assert().success();
    let after = read_json(&path);
    assert_eq!(after["exif"]["Make"], Value::String("Single".to_string()));
    assert_eq!(after["exif"]["ISO"], json!(200));
    // Chunk text is text: a bare JSON scalar round-trips as its string form.
    assert_eq!(after["custom"]["PngText"]["trailing"], Value::String("true".to_string()));
}

#[test]
fn set_invalid_json_leaves_file_untouched() {
    let (dir, path) = work_copy("photo.jpg");
    let before = std::fs::read(&path).unwrap();
    run_ime().arg(&path).arg("--set").arg("{not valid").assert().failure().code(1).stdout(predicate::str::is_empty());
    assert_eq!(std::fs::read(&path).unwrap(), before, "file must be untouched");
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1, "no temp files may be left behind");
}

#[test]
fn set_rejects_unknown_exif_tags_and_usercomment() {
    for payload in [r#"{"exif": {"NoSuchTag": 1}}"#, r#"{"exif": {"UserComment": "hi"}}"#, r#"{"exif": {"ExifOffset": 5}}"#] {
        let (dir, path) = work_copy("photo.png");
        let before = std::fs::read(&path).unwrap();
        run_ime().arg(&path).arg("--set").arg(payload).assert().failure().code(1).stdout(predicate::str::is_empty());
        assert_eq!(std::fs::read(&path).unwrap(), before, "file must be untouched for {payload}");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1, "no temp files may be left behind");
    }
}

#[test]
fn set_rejects_wrong_custom_keys_and_values() {
    for (name, payload) in [("photo.jpg", r#"{"custom": {"PngText": {"a": 1}}}"#), ("photo.webp", r#"{"custom": {"PngText": {"a": 1}}}"#), ("photo.png", r#"{"custom": {"PngText": "not-an-object"}}"#), ("photo.png", r#"{"custom": {"PngText": {"Raw profile type exif": "x"}}}"#), ("photo.jpg", r#"{"custom": {"UserComment": "zażółć"}}"#)] {
        let (dir, path) = work_copy(name);
        let before = std::fs::read(&path).unwrap();
        run_ime().arg(&path).arg("--set").arg(payload).assert().failure().code(1).stdout(predicate::str::is_empty());
        assert_eq!(std::fs::read(&path).unwrap(), before, "file must be untouched for {payload}");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1, "no temp files may be left behind");
    }
}

#[test]
fn set_merges_deep_inside_a_png_chunk_document() {
    let (_dir, path) = work_copy("photo.png");
    run_ime().arg(&path).arg("--set").arg(r#"{"custom": {"PngText": {"workflow": {"rating": 9}}}}"#).assert().success();
    let after = read_json(&path)["custom"]["PngText"].clone();
    assert_eq!(after["workflow"]["rating"], json!(9));
    assert_eq!(after["workflow"]["project"], Value::String("stage1".to_string()), "sibling keys stay");
    assert!(after["workflow"]["nested"].is_object(), "sibling keys stay");
    assert_eq!(after["comment"], Value::String("a stage1 photo".to_string()), "other chunks stay");
}

#[test]
fn set_usercomment_transitions_between_string_and_object() {
    let (_dir, note) = work_copy("note.jpg");
    run_ime().arg(&note).arg("--set").arg(r#"{"custom": {"UserComment": {"a": 1}}}"#).assert().success();
    assert_eq!(read_json(&note)["custom"]["UserComment"], json!({"a": 1}));

    let (_dir, photo) = work_copy("photo.jpg");
    run_ime().arg(&photo).arg("--set").arg(r#"{"custom": {"UserComment": "just text"}}"#).assert().success();
    assert_eq!(read_json(&photo)["custom"]["UserComment"], Value::String("just text".to_string()));
}

#[test]
fn set_pngtext_writes_itxt_chunks() {
    let (_dir, path) = work_copy("bare.png");
    run_ime().arg(&path).arg("--set").arg(r#"{"custom": {"PngText": {"b": "second", "a": "first"}}}"#).assert().success();
    let bytes = std::fs::read(&path).unwrap();
    assert!(common::png_chunk_types(&bytes).contains(&"iTXt".to_string()), "custom writes must use iTXt");
    assert_eq!(common::png_itxt_text(&bytes, "a").as_deref(), Some("first"));
    assert_eq!(common::png_itxt_text(&bytes, "b").as_deref(), Some("second"));
    // Keywords land sorted for deterministic output regardless of input order.
    let kinds: Vec<String> = common::png_itxt_keywords(&bytes);
    assert_eq!(kinds, vec!["a".to_string(), "b".to_string()]);
}

#[test]
fn set_rejects_wrong_value_types() {
    for payload in [
        r#"{"exif": {"Orientation": "not-a-number"}}"#,
        r#"{"exif": {"Orientation": 70000}}"#,
        r#"{"exif": {"ExposureTime": "soon"}}"#,
        r#"{"exif": {"ExposureTime": "1/0"}}"#,
        r#"{"exif": {"ExposureTime": "5000000000/1"}}"#,
        r#"{"exif": {"ExposureTime": "1/5000000000"}}"#,
        r#"{"exif": {"GPSLatitude": ["1/1", "2/1"]}}"#,
        r#"{"exif": {"Make": 42}}"#,
        r#"{"exif": {"Make": "Zażółć"}}"#,
        r#"{"exif": {"GPSLatitudeRef": "North"}}"#,
        r#"{"custom": 5}"#,
        r#"{"bogus": {}}"#,
        r#"[1, 2]"#,
    ] {
        let (_dir, path) = work_copy("photo.jpg");
        let before = std::fs::read(&path).unwrap();
        run_ime().arg(&path).arg("--set").arg(payload).assert().failure().code(1).stdout(predicate::str::is_empty());
        assert_eq!(std::fs::read(&path).unwrap(), before, "file must be untouched for {payload}");
    }
}

#[test]
fn set_on_bare_files_creates_metadata() {
    for name in ["bare.png", "bare.jpg", "bare.webp", "simple_vp8.webp", "simple_vp8l.webp"] {
        let (_dir, path) = work_copy(name);
        let payload = if name.ends_with(".png") { r#"{"exif": {"Make": "Born", "ISO": 100}, "custom": {"PngText": {"k": "v"}}}"#.to_string() } else { r#"{"exif": {"Make": "Born", "ISO": 100}, "custom": {"UserComment": "v"}}"#.to_string() };
        run_ime().arg(&path).arg("--set").arg(payload).assert().success();
        let after = read_json(&path);
        assert_eq!(after["exif"]["Make"], Value::String("Born".to_string()), "{name}");
        assert_eq!(after["exif"]["ISO"], json!(100), "{name}");
        if name.ends_with(".png") {
            assert_eq!(after["custom"]["PngText"]["k"], Value::String("v".to_string()), "{name}");
        } else {
            assert_eq!(after["custom"]["UserComment"], Value::String("v".to_string()), "{name}");
        }
    }
}

#[test]
fn set_preserves_xmp_app1_segment_before_exif() {
    let (_dir, path) = work_copy("photo.jpg");
    let original = std::fs::read(&path).unwrap();
    let xmp_payload = b"http://ns.adobe.com/xap/1.0/\0<x:xmpmeta>test</x:xmpmeta>";
    let mut xmp_segment = vec![0xFF, 0xE1];
    xmp_segment.extend_from_slice(&((xmp_payload.len() + 2) as u16).to_be_bytes());
    xmp_segment.extend_from_slice(xmp_payload);
    let mut crafted = original[..2].to_vec();
    crafted.extend_from_slice(&xmp_segment);
    crafted.extend_from_slice(&original[2..]);
    std::fs::write(&path, &crafted).unwrap();

    run_ime().arg(&path).arg("--set").arg(r#"{"exif": {"Make": "XmpTest"}}"#).assert().success();
    let after = std::fs::read(&path).unwrap();
    assert!(after.windows(xmp_payload.len()).any(|window| window == xmp_payload), "XMP segment must survive a --set");
    assert_eq!(read_json(&path)["exif"]["Make"], Value::String("XmpTest".to_string()));

    // Clearing every tag must not lose the XMP segment either.
    run_ime().arg(&path).arg("--set").arg(r#"{"exif": null, "custom": null}"#).assert().success();
    let after = std::fs::read(&path).unwrap();
    assert!(after.windows(xmp_payload.len()).any(|window| window == xmp_payload), "XMP segment must survive clearing exif/custom");
    assert!(read_json(&path).get("exif").is_none());
}

#[test]
#[cfg(unix)]
fn set_through_symlink_modifies_target_and_keeps_link() {
    let (dir, real) = work_copy("photo.jpg");
    let link = dir.path().join("link.jpg");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    run_ime().arg(&link).arg("--set").arg(r#"{"exif": {"Make": "ViaLink"}}"#).assert().success();
    assert!(link.is_symlink(), "the symlink itself must survive the write");
    assert_eq!(read_json(&real)["exif"]["Make"], Value::String("ViaLink".to_string()));
}

#[test]
#[cfg(unix)]
fn output_through_symlink_modifies_target_and_keeps_link() {
    let (dir, real) = work_copy("photo.jpg");
    let link = dir.path().join("out-link.jpg");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    run_ime().arg(&real).arg("--set").arg(r#"{"exif": {"Make": "OutLink"}}"#).arg("--output").arg(&link).assert().success();
    assert!(link.is_symlink(), "the symlink itself must survive the write");
    assert_eq!(read_json(&real)["exif"]["Make"], Value::String("OutLink".to_string()));
}

fn test_crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xEDB8_8320 & (crc & 1).wrapping_neg());
        }
    }
    !crc
}

fn png_chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let mut crc_input = kind.to_vec();
    crc_input.extend_from_slice(data);
    out.extend_from_slice(&test_crc32(&crc_input).to_be_bytes());
    out
}

/// A PNG carrying photo.jpg's EXIF (including its UserComment JSON payload)
/// as an eXIf chunk, as produced by a format converter.
fn png_with_jpeg_exif() -> (tempfile::TempDir, std::path::PathBuf) {
    let jpg = std::fs::read(fixture("photo.jpg")).unwrap();
    assert_eq!(&jpg[6..12], b"Exif\0\0");
    let seg_len = u16::from_be_bytes([jpg[4], jpg[5]]) as usize;
    let tiff = &jpg[12..4 + seg_len];
    let bare = std::fs::read(fixture("bare.png")).unwrap();
    let mut out = bare[..8].to_vec();
    let mut pos = 8;
    let mut inserted = false;
    while pos + 8 <= bare.len() {
        let len = u32::from_be_bytes([bare[pos], bare[pos + 1], bare[pos + 2], bare[pos + 3]]) as usize;
        let kind: &[u8; 4] = bare[pos + 4..pos + 8].try_into().unwrap();
        if kind == b"IDAT" && !inserted {
            out.extend(png_chunk(b"eXIf", tiff));
            inserted = true;
        }
        out.extend(png_chunk(kind, &bare[pos + 8..pos + 8 + len]));
        pos += 12 + len;
        if kind == b"IEND" {
            break;
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("converted.png");
    std::fs::write(&path, &out).unwrap();
    (dir, path)
}

#[test]
fn png_user_comment_surfaces_and_survives_unrelated_edits() {
    let stage1 = json!({"nested": {"a": [1, 2], "s": "x"}, "project": "stage1", "rating": 5});

    // Read: visible under custom, never under exif.
    let (_dir, path) = png_with_jpeg_exif();
    let value = read_json(&path);
    assert_eq!(value["custom"]["UserComment"], stage1);
    assert!(value["exif"].as_object().unwrap().get("UserComment").is_none());

    // An unrelated exif edit must not destroy the payload.
    let (_dir, path) = png_with_jpeg_exif();
    run_ime().arg(&path).arg("--set").arg(r#"{"exif": {"Make": "KeepUc"}}"#).assert().success();
    let value = read_json(&path);
    assert_eq!(value["exif"]["Make"], json!("KeepUc"));
    assert_eq!(value["custom"]["UserComment"], stage1);

    // Clearing exif keeps it (it lives under custom now).
    let (_dir, path) = png_with_jpeg_exif();
    run_ime().arg(&path).arg("--set").arg(r#"{"exif": null}"#).assert().success();
    let value = read_json(&path);
    assert!(value.get("exif").is_none());
    assert_eq!(value["custom"]["UserComment"], stage1);

    // Clearing custom removes it.
    let (_dir, path) = png_with_jpeg_exif();
    run_ime().arg(&path).arg("--set").arg(r#"{"custom": null}"#).assert().success();
    let value = read_json(&path);
    assert!(value.get("custom").is_none());
    assert_eq!(value["exif"]["Make"], json!("TestMake"));

    // Setting a new UserComment deep-merges into the existing payload.
    let (_dir, path) = png_with_jpeg_exif();
    run_ime().arg(&path).arg("--set").arg(r#"{"custom": {"UserComment": {"new": 1}}}"#).assert().success();
    assert_eq!(read_json(&path)["custom"]["UserComment"], json!({"nested": {"a": [1, 2], "s": "x"}, "new": 1, "project": "stage1", "rating": 5}));
}

#[test]
#[cfg(unix)]
fn paths_with_non_utf8_names_work() {
    use std::os::unix::ffi::OsStringExt;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(std::ffi::OsString::from_vec(b"bad\xff.jpg".to_vec()));
    std::fs::copy(fixture("photo.jpg"), &path).unwrap();
    assert_eq!(read_json(&path)["exif"]["Make"], json!("TestMake"));

    let out = dir.path().join(std::ffi::OsString::from_vec(b"out\xff.jpg".to_vec()));
    run_ime().arg(&path).arg("--set").arg(r#"{"exif": {"Make": "NonUtf8"}}"#).arg("--output").arg(&out).assert().success();
    assert_eq!(read_json(&out)["exif"]["Make"], json!("NonUtf8"));

    // A non-UTF-8 payload file via --set @... works too.
    let payload_path = dir.path().join(std::ffi::OsString::from_vec(b"payload\xff.json".to_vec()));
    std::fs::write(&payload_path, r#"{"exif": {"Make": "ViaAtFile"}}"#).unwrap();
    let mut at_arg = std::ffi::OsString::from_vec(b"@".to_vec());
    at_arg.push(&payload_path);
    run_ime().arg(&path).arg("--set").arg(&at_arg).assert().success();
    assert_eq!(read_json(&path)["exif"]["Make"], json!("ViaAtFile"));
}

#[test]
fn set_warns_when_dropping_unknown_exif_tags() {
    let (_dir, path) = work_copy("photo.jpg");
    let mut bytes = std::fs::read(&path).unwrap();
    // Repoint the Software entry (tag 0x0131, ASCII type) at a code the
    // encoder does not know.
    let pos = bytes.windows(4).position(|w| w[0] == 0x31 && w[1] == 0x01 && w[2] == 0x02 && w[3] == 0x00).expect("Software IFD entry");
    bytes[pos] = 0x01;
    bytes[pos + 1] = 0xEF;
    std::fs::write(&path, &bytes).unwrap();
    assert!(read_json(&path)["exif"].get("Software").is_none(), "patched tag must be hidden from reads");

    run_ime().arg(&path).arg("--set").arg(r#"{"exif": {"Make": "WarnTest"}}"#).assert().success().stderr(predicate::str::contains("unknown EXIF"));
    assert_eq!(read_json(&path)["exif"]["Make"], json!("WarnTest"));
}

#[test]
fn output_to_missing_directory_reports_the_io_error() {
    let (_dir, path) = work_copy("photo.jpg");
    let missing = path.parent().unwrap().join("nope").join("out.jpg");
    #[cfg(windows)]
    let expected = "The system cannot find";
    #[cfg(not(windows))]
    let expected = "No such file or directory";
    run_ime().arg(&path).arg("--set").arg(r#"{"exif": {"Make": "X"}}"#).arg("--output").arg(&missing).assert().failure().stderr(predicate::str::contains(expected));
}

#[test]
fn output_leaves_original_untouched() {
    let (_dir, path) = work_copy("photo.png");
    let before = std::fs::read(&path).unwrap();
    let out = path.with_extension("out.png");
    run_ime().arg(&path).arg("--set").arg(r#"{"exif": {"Make": "Copy"}}"#).arg("--output").arg(&out).assert().success().stdout(predicate::str::is_empty());
    assert_eq!(std::fs::read(&path).unwrap(), before, "original must be byte-identical");
    assert_eq!(read_json(&out)["exif"]["Make"], Value::String("Copy".to_string()));

    // Existing destination is overwritten silently.
    run_ime().arg(&path).arg("--set").arg(r#"{"exif": {"Make": "Again"}}"#).arg("--output").arg(&out).assert().success();
    assert_eq!(read_json(&out)["exif"]["Make"], Value::String("Again".to_string()));
}

#[test]
fn output_dash_writes_image_to_stdout() {
    let (_dir, path) = work_copy("photo.jpg");
    let before = std::fs::read(&path).unwrap();
    let file_out = path.with_extension("out.jpg");
    run_ime().arg(&path).arg("--set").arg(r#"{"exif": {"Make": "Streamed"}}"#).arg("--output").arg(&file_out).assert().success();
    let file_bytes = std::fs::read(&file_out).unwrap();

    let assert = run_ime().arg(&path).arg("--set").arg(r#"{"exif": {"Make": "Streamed"}}"#).arg("--output").arg("-").assert().success();
    assert_eq!(assert.get_output().stdout, file_bytes, "stdout image must equal file output");
    assert_eq!(std::fs::read(&path).unwrap(), before, "original must be untouched");

    // The streamed bytes are a valid image carrying the change.
    let streamed = path.with_extension("streamed.jpg");
    std::fs::write(&streamed, &assert.get_output().stdout).unwrap();
    assert_eq!(read_json(&streamed)["exif"]["Make"], Value::String("Streamed".to_string()));
}

#[test]
fn stdin_image_with_stdout_output() {
    let input = std::fs::read(fixture("photo.png")).unwrap();
    let mut cmd = run_ime();
    let assert = cmd.arg("-").arg("--set").arg(r#"{"custom": {"PngText": {"pipe": "flowing"}}}"#).arg("--output").arg("-").write_stdin(input).assert().success();
    let dir = tempfile::tempdir().unwrap();
    let roundtrip = dir.path().join("roundtrip.png");
    std::fs::write(&roundtrip, &assert.get_output().stdout).unwrap();
    assert_eq!(read_json(&roundtrip)["custom"]["PngText"]["pipe"], Value::String("flowing".to_string()));
}

#[test]
fn set_is_deterministic() {
    for name in photo_names() {
        let (_dir, first) = work_copy(name);
        let (_dir2, second) = work_copy(name);
        let payload = set_payload(r#"{"Make": "Det", "GPSLatitude": ["9/1", "8/1", "7/1"]}"#, name, r#"{"b": 1, "a": [3, 2, 1]}"#);
        run_ime().arg(&first).arg("--set").arg(&payload).assert().success();
        run_ime().arg(&second).arg("--set").arg(&payload).assert().success();
        assert_eq!(std::fs::read(&first).unwrap(), std::fs::read(&second).unwrap(), "{name}: identical inputs must give identical files");

        // Custom key order in the input must not affect the output bytes.
        let (_dir3, third) = work_copy(name);
        run_ime().arg(&third).arg("--set").arg(custom_payload(name, r#"{"a": [3, 2, 1], "b": 1}"#)).assert().success();
        let (_dir4, fourth) = work_copy(name);
        run_ime().arg(&fourth).arg("--set").arg(custom_payload(name, r#"{"b": 1, "a": [3, 2, 1]}"#)).assert().success();
        assert_eq!(std::fs::read(&third).unwrap(), std::fs::read(&fourth).unwrap(), "{name}: custom key order must not affect bytes");
    }
}

#[test]
fn set_preserves_image_data() {
    for name in photo_names() {
        let (_dir, path) = work_copy(name);
        let before = std::fs::read(&path).unwrap();
        let payload = set_payload(r#"{"Make": "Pixels", "ISO": 3200}"#, name, r#"{"x": {"y": [true]}}"#);
        run_ime().arg(&path).arg("--set").arg(&payload).assert().success();
        let after = std::fs::read(&path).unwrap();
        if name.ends_with(".png") {
            assert_eq!(common::png_idat(&before), common::png_idat(&after), "PNG IDAT must be identical");
        } else if name.ends_with(".jpg") {
            assert_eq!(common::jpeg_scan(&before), common::jpeg_scan(&after), "JPEG scan data must be identical");
        } else {
            assert_eq!(common::webp_image_data(&before), common::webp_image_data(&after), "WebP image chunks must be identical");
        }
    }
}

#[test]
fn png_exif_roundtrips_through_ztxt() {
    // `little_exif` stores PNG EXIF in a zTXt chunk that `nom-exif` cannot
    // see; reads must still find it after a write.
    let (_dir, path) = work_copy("bare.png");
    run_ime().arg(&path).arg("--set").arg(r#"{"exif": {"Make": "Ztxt"}}"#).assert().success();
    let bytes = std::fs::read(&path).unwrap();
    assert!(common::png_chunk_types(&bytes).contains(&"zTXt".to_string()), "EXIF must be stored as zTXt");
    assert_eq!(read_json(&path)["exif"]["Make"], Value::String("Ztxt".to_string()));
}

#[test]
fn png_custom_only_set_preserves_exif_bytes() {
    let (_dir, path) = work_copy("photo.png");
    let before = read_json(&path)["exif"].clone();
    run_ime().arg(&path).arg("--set").arg(r#"{"custom": {"PngText": {"only": 1}}}"#).assert().success();
    assert_eq!(read_json(&path)["exif"], before, "EXIF values must be untouched");
    // The eXIf chunk itself must survive byte-for-byte (custom lives in tEXt).
    let after_bytes = std::fs::read(&path).unwrap();
    let mut pos = 8;
    let mut found = false;
    while pos + 8 <= after_bytes.len() {
        let len = u32::from_be_bytes([after_bytes[pos], after_bytes[pos + 1], after_bytes[pos + 2], after_bytes[pos + 3]]) as usize;
        if &after_bytes[pos + 4..pos + 8] == b"eXIf" {
            found = true;
        }
        if &after_bytes[pos + 4..pos + 8] == b"IEND" {
            break;
        }
        pos += 12 + len;
    }
    assert!(found, "eXIf chunk must still be present (not rewritten to zTXt)");
}

#[test]
fn webp_simple_files_are_promoted() {
    for name in ["simple_vp8.webp", "simple_vp8l.webp"] {
        let (_dir, path) = work_copy(name);
        let before = std::fs::read(&path).unwrap();
        run_ime().arg(&path).arg("--set").arg(r#"{"exif": {"Make": "Promoted"}}"#).assert().success();
        let after = std::fs::read(&path).unwrap();
        assert_eq!(&after[12..16], b"VP8X", "{name}: must gain a VP8X chunk");
        assert_eq!(read_json(&path)["exif"]["Make"], Value::String("Promoted".to_string()));
        assert_eq!(common::webp_image_data(&before), common::webp_image_data(&after), "{name}: image data must survive promotion");
    }
}

#[test]
fn usage_errors_for_bad_combinations() {
    let (_dir, path) = work_copy("photo.png");
    run_ime().arg(&path).arg("--set").arg("{}").arg("--wipe").assert().failure().code(2);
    run_ime().arg(&path).arg("--output").arg("x.png").assert().failure().code(2);
    run_ime().arg("--set").arg("{}").assert().failure().code(2);
}

#[test]
fn deeply_nested_set_payload_is_rejected_without_crashing() {
    // Regression: the lenient JSON5 parser recurses without a depth limit,
    // so a deeply nested --set payload overflowed the stack and aborted
    // the process instead of producing a runtime error.
    let (_dir, path) = work_copy("photo.png");
    let before = std::fs::read(&path).unwrap();
    let payload = format!("{{\"exif\":{{\"Make\":{}{}}}}}", "[".repeat(5_000), "]".repeat(5_000));
    run_ime().arg(&path).arg("--set").arg(&payload).assert().failure().code(1);
    assert_eq!(std::fs::read(&path).unwrap(), before, "a rejected payload must not touch the file");
}

#[cfg(unix)]
#[test]
fn in_place_set_preserves_file_permissions() {
    // The atomic rewrite swaps in a fresh temp file; without carrying the
    // permissions over, a 0600 file silently came back world-readable.
    use std::os::unix::fs::PermissionsExt as _;

    let (_dir, path) = work_copy("photo.png");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    run_ime().arg(&path).arg("--set").arg(r#"{"exif": {"Make": "PermMake"}}"#).assert().success();
    let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600, "rewrite must keep the original file permissions");
}

#[test]
fn tiff_is_read_only_for_writes() {
    // TIFF metadata can be read, but --set and --wipe must refuse cleanly
    // (runtime error) and leave the file untouched.
    let (_dir, path) = work_copy("photo.tif");
    let before = std::fs::read(&path).unwrap();

    run_ime().arg(&path).arg("--set").arg(r#"{"exif": {"Make": "Nope"}}"#).assert().failure().code(1);
    assert_eq!(std::fs::read(&path).unwrap(), before, "a refused --set must not touch the TIFF");

    run_ime().arg(&path).arg("--wipe").assert().failure().code(1);
    assert_eq!(std::fs::read(&path).unwrap(), before, "a refused --wipe must not touch the TIFF");
}
