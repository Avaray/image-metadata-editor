use std::path::{Path, PathBuf};

use assert_cmd::Command;
use predicates::prelude::*;
use serde_json::Value;

fn fixtures_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join("fixtures")
}

fn fixture(name: &str) -> PathBuf {
    fixtures_dir().join(name)
}

fn run_read(path: &Path) -> assert_cmd::assert::Assert {
    Command::cargo_bin("ime").unwrap().arg(path).assert()
}

fn stdout_json(assert: assert_cmd::assert::Assert) -> Value {
    let assert = assert.success();
    let output = assert.get_output();
    assert!(output.stderr.is_empty(), "stderr must be empty on success: {:?}", String::from_utf8_lossy(&output.stderr));
    serde_json::from_slice(&output.stdout).expect("stdout must be valid JSON")
}

fn expected_png_custom() -> Value {
    serde_json::json!({"PngText": {"comment": "a stage1 photo", "workflow": {"nested": {"a": [1, 2], "s": "x"}, "project": "stage1", "rating": 5}}})
}

fn expected_comment_custom() -> Value {
    serde_json::json!({"UserComment": {"nested": {"a": [1, 2], "s": "x"}, "project": "stage1", "rating": 5}})
}

fn expected_exif() -> Value {
    serde_json::json!({
        "Artist": "404",
        "Copyright": "CC0 test fixture",
        "DateTimeOriginal": "2026:09:01 12:34:56",
        "ExposureTime": "1/200",
        "FNumber": "28/10",
        "GPSLatitude": ["52/1", "13/1", "0/1"],
        "GPSLatitudeRef": "N",
        "GPSLongitude": ["21/1", "0/1", "0/1"],
        "GPSLongitudeRef": "E",
        "GPSVersionID": [2, 3, 0, 0],
        "ISO": 400,
        "ImageDescription": {"location": "studio", "tags": ["a", "b"]},
        "ImageWidth": 1,
        "Make": "TestMake",
        "Model": "TestModel X1",
        "Orientation": 6,
        "Software": "ime-fixture-gen",
        "XResolution": "300/1",
    })
}

#[test]
fn read_png_prints_exif_and_custom() {
    let value = stdout_json(run_read(&fixture("photo.png")));
    assert_eq!(value, serde_json::json!({"exif": expected_exif(), "custom": expected_png_custom()}));
}

#[test]
fn read_jpeg_prints_exif_and_custom() {
    let value = stdout_json(run_read(&fixture("photo.jpg")));
    assert_eq!(value, serde_json::json!({"exif": expected_exif(), "custom": expected_comment_custom()}));
}

fn app1_segment(payload: &[u8]) -> Vec<u8> {
    let mut segment = vec![0xFF, 0xE1];
    segment.extend_from_slice(&((payload.len() + 2) as u16).to_be_bytes());
    segment.extend_from_slice(payload);
    segment
}

#[test]
fn read_jpeg_with_xmp_app1_before_exif_succeeds() {
    let xmp = app1_segment(b"http://ns.adobe.com/xap/1.0/\0<x:xmpmeta>test</x:xmpmeta>");
    let original = std::fs::read(fixture("photo.jpg")).unwrap();
    let mut crafted = original[..2].to_vec();
    crafted.extend_from_slice(&xmp);
    crafted.extend_from_slice(&original[2..]);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("xmp-first.jpg");
    std::fs::write(&path, &crafted).unwrap();
    let value = stdout_json(run_read(&path));
    assert_eq!(value, serde_json::json!({"exif": expected_exif(), "custom": expected_comment_custom()}));
}

#[test]
fn read_jpeg_with_only_xmp_app1_has_no_metadata() {
    let xmp = app1_segment(b"http://ns.adobe.com/xap/1.0/\0<x:xmpmeta>test</x:xmpmeta>");
    let original = std::fs::read(fixture("photo.jpg")).unwrap();
    // The fixture's first segment is its EXIF APP1: drop it, keep the rest.
    assert_eq!(&original[6..10], b"Exif");
    let segment_len = u16::from_be_bytes([original[4], original[5]]) as usize;
    let exif_end = 4 + segment_len;
    let mut crafted = original[..2].to_vec();
    crafted.extend_from_slice(&xmp);
    crafted.extend_from_slice(&original[exif_end..]);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("xmp-only.jpg");
    std::fs::write(&path, &crafted).unwrap();
    let value = stdout_json(run_read(&path));
    assert_eq!(value, serde_json::json!({}));
}

#[test]
fn read_webp_prints_exif_and_custom() {
    let value = stdout_json(run_read(&fixture("photo.webp")));
    assert_eq!(value, serde_json::json!({"exif": expected_exif(), "custom": expected_comment_custom()}));
}

#[test]
fn read_comfyui_chunks_as_nested_pngtext() {
    let value = stdout_json(run_read(&fixture("comfy.png")));
    let texts = &value["custom"]["PngText"];
    assert_eq!(texts["workflow"]["3"]["class_type"], Value::String("KSampler".to_string()));
    assert_eq!(texts["prompt"]["3"]["seed"], serde_json::json!(42));
}

#[test]
fn read_plain_text_comment_as_raw_string() {
    let value = stdout_json(run_read(&fixture("note.jpg")));
    assert_eq!(value["custom"]["UserComment"], Value::String("vacation in the mountains".to_string()));
}

#[test]
fn read_native_and_legacy_png_chunks_transparently() {
    let value = stdout_json(run_read(&fixture("ancillary.png")));
    let texts = value["custom"]["PngText"].as_object().unwrap();
    assert_eq!(texts["Comment"], Value::String("hello".to_string()), "zTXt chunk must surface");
    let legacy = texts["ime:custom"].as_str().unwrap();
    assert_eq!(legacy.len(), 120, "legacy blob must surface as-is, not migrate");
    assert!(legacy.chars().all(|c| c.is_ascii_hexdigit()));
}

#[test]
fn reads_file_with_misleading_extension() {
    let dir = tempfile::tempdir().unwrap();
    let renamed_png = dir.path().join("photo.dat");
    std::fs::copy(fixture("photo.png"), &renamed_png).unwrap();
    let value = stdout_json(run_read(&renamed_png));
    assert_eq!(value["exif"]["Make"], Value::String("TestMake".to_string()));

    let renamed_jpg = dir.path().join("photo.png");
    std::fs::copy(fixture("photo.jpg"), &renamed_jpg).unwrap();
    let value = stdout_json(run_read(&renamed_jpg));
    assert_eq!(value["exif"]["Make"], Value::String("TestMake".to_string()));
}

#[test]
fn select_keeps_only_listed_dotted_paths() {
    let picked = stdout_json(Command::cargo_bin("ime").unwrap().arg(fixture("photo.png")).arg("--select").arg("exif.Make,custom.PngText.workflow.project,exif.NoSuchTag").assert());
    assert_eq!(picked, serde_json::json!({"exif": {"Make": "TestMake"}, "custom": {"PngText": {"workflow": {"project": "stage1"}}}}));

    let emptied = stdout_json(Command::cargo_bin("ime").unwrap().arg(fixture("photo.png")).arg("--select").arg("exif.NoSuchTag").assert());
    assert_eq!(emptied, Value::Object(Default::default()));
}

#[test]
fn no_exif_and_no_custom_drop_sections() {
    let without_exif = stdout_json(Command::cargo_bin("ime").unwrap().arg(fixture("photo.png")).arg("--no-exif").assert());
    assert_eq!(without_exif, serde_json::json!({"custom": expected_png_custom()}));

    let without_custom = stdout_json(Command::cargo_bin("ime").unwrap().arg(fixture("photo.png")).arg("--no-custom").assert());
    assert_eq!(without_custom, serde_json::json!({"exif": expected_exif()}));

    let bare = stdout_json(Command::cargo_bin("ime").unwrap().arg(fixture("photo.png")).arg("--no-exif").arg("--no-custom").assert());
    assert_eq!(bare, Value::Object(Default::default()));
}

#[test]
fn truncate_cuts_long_strings_and_records_length() {
    let value = stdout_json(Command::cargo_bin("ime").unwrap().arg(fixture("photo.png")).arg("--truncate").arg("5").assert());
    assert_eq!(value["exif"]["Make"], Value::String("TestM…[truncated, 8 chars total]".to_string()));
    assert_eq!(value["exif"]["ISO"], serde_json::json!(400), "non-strings stay untouched");
    assert_eq!(value["exif"]["Artist"], Value::String("404".to_string()), "short strings stay untouched");
}

#[test]
fn projection_flags_reject_writes_and_bad_values() {
    for args in [vec!["--no-exif", "--wipe"], vec!["--select", "exif.Make", "--set", "{}"], vec!["--truncate", "ten"], vec!["--select", "exif..Make"], vec!["--select", ""]] {
        let mut cmd = Command::cargo_bin("ime").unwrap();
        cmd.arg(fixture("photo.png"));
        for arg in &args {
            cmd.arg(arg);
        }
        cmd.assert().failure().code(2);
    }
}

#[test]
fn info_prints_file_facts() {
    let png = stdout_json(Command::cargo_bin("ime").unwrap().arg(fixture("photo.png")).arg("--info").assert());
    assert_eq!(png["format"], "png");
    assert_eq!(png["size_bytes"], 652);
    assert_eq!(png["width"], 1);
    assert_eq!(png["height"], 1);
    assert_eq!(png["has_exif"], true);
    assert_eq!(png["exif_tag_count"], 18);
    assert_eq!(png["has_custom"], true);
    assert_eq!(png["custom_key_count"], 1);
    assert_eq!(png["unknown_tag_count"], 0);
    assert!(png["path"].as_str().unwrap().ends_with("photo.png"));

    let bare = stdout_json(Command::cargo_bin("ime").unwrap().arg(fixture("bare.png")).arg("--info").assert());
    assert_eq!(bare["has_exif"], false);
    assert_eq!(bare["exif_tag_count"], 0);
    assert_eq!(bare["has_custom"], false);
    assert_eq!(bare["custom_key_count"], 0);

    // The JPEG/WebP fixtures carry no frame header with dimensions in the
    // JPEG case, so width/height must be null there rather than invented.
    let jpeg = stdout_json(Command::cargo_bin("ime").unwrap().arg(fixture("photo.jpg")).arg("--info").assert());
    assert_eq!(jpeg["format"], "jpeg");
    assert_eq!(jpeg["width"], Value::Null);
    assert_eq!(jpeg["height"], Value::Null);
    let webp = stdout_json(Command::cargo_bin("ime").unwrap().arg(fixture("photo.webp")).arg("--info").assert());
    assert_eq!(webp["format"], "webp");
    assert_eq!(webp["width"], 1);
}

#[test]
fn info_rejects_conflicts_and_directories() {
    for args in [vec!["--info", "--wipe"], vec!["--info", "--set", "{}"], vec!["--info", "--no-exif"], vec!["--info", "--recursive"]] {
        let mut cmd = Command::cargo_bin("ime").unwrap();
        cmd.arg(fixture("photo.png"));
        for arg in &args {
            cmd.arg(arg);
        }
        cmd.assert().failure().code(2);
    }
    // A directory has no single file to describe.
    Command::cargo_bin("ime").unwrap().arg(fixtures_dir()).arg("--info").assert().failure().code(2);
    // Bare --info is a usage error, never a TUI launch.
    Command::cargo_bin("ime").unwrap().arg("--info").assert().failure().code(2).stderr(predicate::str::contains("missing <file> argument"));
}

#[test]
fn rejects_non_image_file() {
    run_read(&fixture("not_an_image.txt")).failure().code(1).stdout(predicate::str::is_empty()).stderr(predicate::str::contains("unsupported image format"));
}

#[test]
fn rejects_corrupt_file() {
    run_read(&fixture("corrupt.jpg")).failure().code(1).stdout(predicate::str::is_empty()).stderr(predicate::str::contains("cannot read metadata"));
}

#[test]
fn bare_files_print_empty_object() {
    for name in ["bare.png", "bare.jpg", "bare.webp"] {
        let value = stdout_json(run_read(&fixture(name)));
        assert_eq!(value, Value::Object(Default::default()), "{name} must print an empty object");
    }
}

#[test]
fn traversal_embeds_objects_but_not_scalars() {
    let value = stdout_json(run_read(&fixture("photo.png")));
    assert!(value["exif"]["ImageDescription"].is_object(), "embedded JSON object must be traversed");
    assert_eq!(value["exif"]["Artist"], Value::String("404".to_string()), "numeric-looking string must stay a string");
}

#[test]
fn user_comment_never_appears_under_exif() {
    for name in ["photo.jpg", "photo.webp", "photo.png"] {
        let value = stdout_json(run_read(&fixture(name)));
        assert!(!value["exif"].as_object().unwrap().contains_key("UserComment"), "{name} must not expose UserComment under exif");
    }
}

#[test]
fn structural_pointer_tags_are_hidden() {
    for name in ["photo.png", "photo.jpg", "photo.webp"] {
        let value = stdout_json(run_read(&fixture(name)));
        let exif = value["exif"].as_object().unwrap();
        for key in ["ExifOffset", "GPSInfo", "InteropOffset", "StripOffsets", "StripByteCounts", "ThumbnailOffset", "ThumbnailLength"] {
            assert!(!exif.contains_key(key), "{name} must not expose structural tag {key}");
        }
    }
}

#[test]
fn reads_image_from_stdin() {
    let bytes = std::fs::read(fixture("photo.jpg")).unwrap();
    let mut cmd = Command::cargo_bin("ime").unwrap();
    let assert = cmd.arg("-").write_stdin(bytes).assert();
    let value = stdout_json(assert);
    assert_eq!(value, serde_json::json!({"exif": expected_exif(), "custom": expected_comment_custom()}));
}

#[test]
fn list_tags_prints_the_tag_catalog() {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_ime")).arg("--list-tags").output().unwrap();
    assert!(output.status.success(), "stderr: {}", String::from_utf8_lossy(&output.stderr));
    let document: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let tags = document["tags"].as_array().unwrap();
    assert!(tags.len() > 100);
    let find = |name: &str| tags.iter().find(|tag| tag["name"] == name).unwrap().clone();
    let make = find("Make");
    assert_eq!(make["code"], "0x010F");
    assert_eq!(make["settable"], true);
    assert_eq!(make["value_type"], "text");
    let latitude = find("GPSLatitude");
    assert_eq!(latitude["value_type"], "urational_list");
    assert_eq!(latitude["count"], 3);
    let comment = find("UserComment");
    assert_eq!(comment["settable"], false);
    assert_eq!(comment["value_type"], "custom");

    let conflict = std::process::Command::new(env!("CARGO_BIN_EXE_ime")).arg("--list-tags").arg("photo.jpg").output().unwrap();
    assert_eq!(conflict.status.code(), Some(2));
}

#[test]
fn json_errors_wraps_errors_in_a_json_envelope() {
    let usage = std::process::Command::new(env!("CARGO_BIN_EXE_ime")).arg("--json-errors").arg("--bogus-flag").output().unwrap();
    assert_eq!(usage.status.code(), Some(2));
    assert!(usage.stdout.is_empty());
    let envelope: serde_json::Value = serde_json::from_slice(&usage.stderr).unwrap();
    assert_eq!(envelope["kind"], "usage");
    assert_eq!(envelope["exit_code"], 2);
    assert!(envelope["error"].as_str().unwrap().contains("--bogus-flag"));

    let runtime = std::process::Command::new(env!("CARGO_BIN_EXE_ime")).arg("--json-errors").arg("no-such-file.jpg").output().unwrap();
    assert_eq!(runtime.status.code(), Some(1));
    let envelope: serde_json::Value = serde_json::from_slice(&runtime.stderr).unwrap();
    assert_eq!(envelope["kind"], "runtime");
    assert_eq!(envelope["exit_code"], 1);
}

#[test]
fn exit_codes_for_missing_file_bad_flag_and_info_flags() {
    Command::cargo_bin("ime").unwrap().arg(fixture("does-not-exist.png")).assert().failure().code(1);
    Command::cargo_bin("ime").unwrap().arg(fixture("photo.png")).arg("--nope").assert().failure().code(2);
    Command::cargo_bin("ime").unwrap().arg("--help").assert().success().code(0);
    Command::cargo_bin("ime").unwrap().arg("--version").assert().success().code(0).stdout(predicate::str::contains(env!("CARGO_PKG_VERSION")));
}

/// Bitwise CRC-32 (ISO-HDLC), for crafting PNG chunks in tests.
fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xEDB8_8320 & (0u32.wrapping_sub(crc & 1)));
        }
    }
    !crc
}

fn png_chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut out = (data.len() as u32).to_be_bytes().to_vec();
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let mut crc_input = kind.to_vec();
    crc_input.extend_from_slice(data);
    out.extend_from_slice(&crc32(&crc_input).to_be_bytes());
    out
}

/// `photo.png` with `extra` inserted just before its `IEND` chunk, written
/// to a fresh temp file.
fn crafted_png(extra: Vec<u8>) -> (tempfile::TempDir, PathBuf) {
    let mut bytes = std::fs::read(fixture("photo.png")).unwrap();
    assert_eq!(&bytes[bytes.len() - 8..bytes.len() - 4], b"IEND", "fixture must end with an IEND chunk");
    bytes.truncate(bytes.len() - 12);
    bytes.extend_from_slice(&extra);
    bytes.extend_from_slice(&png_chunk(b"IEND", &[]));
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("crafted.png");
    std::fs::write(&path, &bytes).unwrap();
    (dir, path)
}

#[test]
fn deeply_nested_custom_text_stays_a_string_instead_of_crashing() {
    // Regression: the smart-JSON traversal recursed without a depth bound
    // (json5 happily parses arbitrarily deep input), so a crafted text
    // chunk aborted the process with a stack overflow.
    let deep = format!("{}{}", "[".repeat(60_000), "]".repeat(60_000));
    let mut text_data = b"deep\0".to_vec();
    text_data.extend_from_slice(deep.as_bytes());
    let (_dir, path) = crafted_png(png_chunk(b"tEXt", &text_data));

    let value = stdout_json(run_read(&path));
    assert_eq!(value["custom"]["PngText"]["deep"], Value::String(deep), "over-deep JSON must not be embedded, but must not crash either");
}

#[test]
fn ztxt_chunk_decompressing_past_the_cap_is_skipped() {
    // Regression: compressed text chunks were inflated without bound, so a
    // small zTXt chunk could expand to gigabytes (zip bomb) and hang/OOM
    // the read. The 32 MiB cap is part of the behavior under test here via
    // a payload just past it.
    let compressed = miniz_oxide::deflate::compress_to_vec_zlib(&vec![b'A'; 33 * 1024 * 1024], 6);
    let mut ztxt_data = b"bomb\0\0".to_vec();
    ztxt_data.extend_from_slice(&compressed);
    let (_dir, path) = crafted_png(png_chunk(b"zTXt", &ztxt_data));

    let value = stdout_json(run_read(&path));
    let png_text = &value["custom"]["PngText"];
    assert!(png_text.get("bomb").is_none(), "over-cap chunk must be treated as undecodable: {png_text}");
    assert_eq!(png_text["workflow"]["project"], "stage1", "sibling chunks must survive a skipped bomb chunk");
}

#[test]
fn info_reports_apng_animation() {
    // A PNG whose chunk stream declares APNG (`acTL` present) must report
    // `animated: true`; a plain PNG reports false.
    let base = std::fs::read(fixture("photo.png")).unwrap();
    let mut pos = 8;
    let (idat_start, _idat_end) = loop {
        let len = u32::from_be_bytes(base[pos..pos + 4].try_into().unwrap()) as usize;
        if &base[pos + 4..pos + 8] == b"IDAT" {
            break (pos, pos + 12 + len);
        }
        pos += 12 + len;
    };
    let mut actl_data = 2u32.to_be_bytes().to_vec();
    actl_data.extend_from_slice(&0u32.to_be_bytes());
    let mut out = base[..idat_start].to_vec();
    out.extend_from_slice(&png_chunk(b"acTL", &actl_data));
    out.extend_from_slice(&base[idat_start..]);

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("anim.png");
    std::fs::write(&path, &out).unwrap();

    let animated = stdout_json(Command::cargo_bin("ime").unwrap().arg(&path).arg("--info").assert());
    assert_eq!(animated["animated"], true);
    assert_eq!(animated["format"], "png");

    let plain = stdout_json(Command::cargo_bin("ime").unwrap().arg(fixture("photo.png")).arg("--info").assert());
    assert_eq!(plain["animated"], false);
}

#[test]
fn tiff_reads_metadata_and_dimensions() {
    // TIFF is read-only: detection by magic bytes, EXIF via the TIFF parser,
    // dimensions from IFD0 ImageWidth/ImageLength.
    let value = stdout_json(run_read(&fixture("photo.tif")));
    assert_eq!(value["exif"]["Make"], "TestMake");
    assert_eq!(value["exif"]["Model"], "TestModel X1");
    assert_eq!(value["exif"]["ImageWidth"], 1);
    assert_eq!(value["exif"]["ImageHeight"], 1);

    let info = stdout_json(Command::cargo_bin("ime").unwrap().arg(fixture("photo.tif")).arg("--info").assert());
    assert_eq!(info["format"], "tiff");
    assert_eq!(info["width"], 1);
    assert_eq!(info["height"], 1);
    assert_eq!(info["animated"], false);
}
