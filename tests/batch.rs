mod common;

use std::path::{Path, PathBuf};

use predicates::prelude::*;
use serde_json::{Value, json};

use common::{fixture, read_json, run_ime};

/// Build a temp work dir from `(source_fixture, relative_dest)` pairs,
/// creating parent directories as needed. Returns the temp dir (kept alive)
/// and its path.
fn work_dir(files: &[(&str, &str)]) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    for (src, dest) in files {
        let path = dir.path().join(dest);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::copy(fixture(src), &path).unwrap();
    }
    let root = dir.path().to_path_buf();
    (dir, root)
}

#[test]
fn batch_backup_writes_dot_bak_next_to_each_rewritten_file() {
    let (_dir, root) = work_dir(&[("photo.jpg", "a.jpg"), ("photo.png", "b.png")]);
    let a_before = std::fs::read(root.join("a.jpg")).unwrap();
    let b_before = std::fs::read(root.join("b.png")).unwrap();
    run_ime().arg(&root).arg("--set").arg(r#"{"exif": {"Make": "BatchBackup"}}"#).arg("--backup").assert().success();
    assert_eq!(std::fs::read(root.join("a.jpg.bak")).unwrap(), a_before);
    assert_eq!(std::fs::read(root.join("b.png.bak")).unwrap(), b_before);
    assert_eq!(read_json(&root.join("a.jpg"))["exif"]["Make"], "BatchBackup");
}

#[test]
fn batch_write_report_captures_per_file_results() {
    let (_dir, root) = work_dir(&[("photo.jpg", "good.jpg"), ("corrupt.jpg", "bad.jpg"), ("bare.png", "note.txt")]);
    let report = root.join("report.json");
    run_ime().arg(&root).arg("--set").arg(r#"{"exif": {"Make": "Reported"}}"#).arg("--report").arg(&report).assert().failure().code(1);
    let document: Value = serde_json::from_str(&std::fs::read_to_string(&report).unwrap()).unwrap();
    // bare.png renamed to note.txt still counts: detection is by magic bytes.
    assert_eq!(document["total"], 3);
    assert_eq!(document["succeeded"], 2);
    assert_eq!(document["failed"], 1);
    let by_path: std::collections::HashMap<&str, &Value> = document["results"].as_array().unwrap().iter().map(|entry| (entry["path"].as_str().unwrap(), entry)).collect();
    let good = by_path[key(&root, "bad.jpg").as_str()];
    assert_eq!(good["status"], "error");
    assert!(!good["error"].as_str().unwrap().is_empty());
    let good = by_path[key(&root, "good.jpg").as_str()];
    assert_eq!(good["status"], "ok");
    assert_eq!(good["changed"], true);
    assert_eq!(good["unknown_tags"], 0);
    assert!(good["error"].is_null());
}

#[test]
fn single_write_report_marks_changed_then_noop() {
    let (_dir, root) = work_dir(&[("photo.jpg", "photo.jpg")]);
    let photo = root.join("photo.jpg");
    let report = root.join("report.json");
    for (make, changed) in [("ReportedMake", true), ("ReportedMake", false)] {
        run_ime().arg(&photo).arg("--set").arg(format!(r#"{{"exif": {{"Make": "{make}"}}}}"#)).arg("--report").arg(&report).assert().success().stdout(predicate::str::is_empty());
        let document: Value = serde_json::from_str(&std::fs::read_to_string(&report).unwrap()).unwrap();
        assert_eq!(document["total"], 1);
        assert_eq!(document["results"][0]["changed"], changed);
        assert_eq!(document["results"][0]["status"], "ok");
    }
}

/// Read a directory through the binary, asserting success and valid JSON.
fn read_batch(dir: &Path, extra: &[&str]) -> Value {
    let mut cmd = run_ime();
    cmd.arg(dir);
    for arg in extra {
        cmd.arg(arg);
    }
    let assert = cmd.assert().success();
    let output = assert.get_output();
    assert!(output.stderr.is_empty(), "stderr must be empty on success: {:?}", String::from_utf8_lossy(&output.stderr));
    serde_json::from_slice(&output.stdout).expect("stdout must be valid JSON")
}

fn key(dir: &Path, name: &str) -> String {
    let mut path = dir.to_path_buf();
    for part in name.split('/') {
        path.push(part);
    }
    path.display().to_string()
}

#[test]
fn batch_read_prints_aggregated_object_without_descending() {
    let (_dir, root) = work_dir(&[("photo.png", "a.png"), ("photo.jpg", "b.jpg"), ("photo.webp", "sub/c.webp")]);
    let value = read_batch(&root, &[]);
    let obj = value.as_object().unwrap();
    assert_eq!(obj.len(), 2, "only top-level images, no subdir descent");
    let png = &obj[&key(&root, "a.png")];
    assert_eq!(png["exif"]["Make"], Value::String("TestMake".to_string()));
    assert_eq!(png["custom"]["PngText"]["workflow"]["project"], Value::String("stage1".to_string()));
    let jpg = &obj[&key(&root, "b.jpg")];
    assert_eq!(jpg["exif"]["Make"], Value::String("TestMake".to_string()));
    assert_eq!(jpg["custom"]["UserComment"]["project"], Value::String("stage1".to_string()));
}

#[test]
fn batch_read_recursive_descends_into_subdirectories() {
    let (_dir, root) = work_dir(&[("photo.png", "a.png"), ("photo.webp", "sub/deep/c.webp")]);
    let value = read_batch(&root, &["--recursive"]);
    let obj = value.as_object().unwrap();
    assert_eq!(obj.len(), 2);
    assert_eq!(obj[&key(&root, "sub/deep/c.webp")]["exif"]["Make"], Value::String("TestMake".to_string()));
}

#[test]
fn batch_read_skips_unsupported_files_silently() {
    let (_dir, root) = work_dir(&[("photo.png", "a.png"), ("not_an_image.txt", "note.txt"), ("not_an_image.txt", "blob.dat")]);
    let value = read_batch(&root, &["--recursive"]);
    let obj = value.as_object().unwrap();
    assert_eq!(obj.len(), 1, "only the image may appear");
    assert!(obj.contains_key(&key(&root, "a.png")));
}

#[test]
fn batch_read_reports_bad_file_and_continues() {
    let (_dir, root) = work_dir(&[("photo.png", "good.png"), ("corrupt.jpg", "bad.jpg")]);
    let assert = run_ime().arg(&root).assert().failure().code(1);
    let output = assert.get_output();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("bad.jpg"), "stderr must name the bad file: {stderr}");
    let value: Value = serde_json::from_slice(&output.stdout).expect("stdout must still be valid JSON");
    let obj = value.as_object().unwrap();
    assert_eq!(obj.len(), 1, "good file still reported");
    assert_eq!(obj[&key(&root, "good.png")]["exif"]["Make"], Value::String("TestMake".to_string()));
}

#[test]
fn batch_read_uses_magic_bytes_not_extension() {
    let (_dir, root) = work_dir(&[("photo.png", "weird.dat"), ("photo.jpg", "other.png")]);
    let value = read_batch(&root, &[]);
    let obj = value.as_object().unwrap();
    assert_eq!(obj.len(), 2, "misleading extensions must still be processed");
}

#[test]
fn batch_read_empty_directory_prints_empty_object() {
    let dir = tempfile::tempdir().unwrap();
    let value = read_batch(dir.path(), &["--recursive"]);
    assert_eq!(value, Value::Object(Default::default()));
}

#[test]
#[cfg(unix)]
fn recursive_follows_symlinked_directories() {
    let (_dir, root) = work_dir(&[("photo.png", "real/a.png")]);
    std::os::unix::fs::symlink(root.join("real"), root.join("linked")).unwrap();
    let value = read_batch(&root, &["--recursive"]);
    let obj = value.as_object().unwrap();
    assert_eq!(obj.len(), 2, "both the real and the symlinked path resolve");
    assert!(obj.contains_key(&key(&root, "real/a.png")));
    assert!(obj.contains_key(&key(&root, "linked/a.png")));
}

#[test]
#[cfg(unix)]
fn recursive_symlink_cycle_is_a_per_file_error_not_a_hang() {
    let (_dir, root) = work_dir(&[("photo.png", "sub/good.png")]);
    std::os::unix::fs::symlink(&root, root.join("sub/loop")).unwrap();
    let assert = run_ime().arg(&root).arg("--recursive").assert().failure().code(1);
    let output = assert.get_output();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("loop"), "stderr must report the cyclic entry: {stderr}");
    let value: Value = serde_json::from_slice(&output.stdout).expect("stdout must still be valid JSON");
    assert_eq!(value.as_object().unwrap().len(), 1, "good file still reported");
}

#[test]
fn batch_set_updates_every_file_with_progress_and_summary() {
    let (_dir, root) = work_dir(&[("photo.png", "a.png"), ("photo.jpg", "b.jpg"), ("not_an_image.txt", "skip.txt")]);
    // One exif payload covers the mixed-format batch (custom shapes differ per format).
    let assert = run_ime().arg(&root).arg("--set").arg(r#"{"exif": {"Make": "Batch"}}"#).assert().success().code(0).stdout(predicate::str::is_empty());
    let stderr = String::from_utf8_lossy(&assert.get_output().stderr);
    let lines: Vec<&str> = stderr.lines().collect();
    assert_eq!(lines.len(), 3, "two progress lines plus summary: {stderr}");
    assert!(lines[0].starts_with("[1/2] OK ") && lines[0].contains("a.png"), "first line: {}", lines[0]);
    assert!(lines[1].starts_with("[2/2] OK ") && lines[1].contains("b.jpg"), "second line: {}", lines[1]);
    assert_eq!(lines[2], "Done: 2/2 succeeded, 0 errors");
    for name in ["a.png", "b.jpg"] {
        assert_eq!(read_json(&root.join(name))["exif"]["Make"], Value::String("Batch".to_string()), "{name} must be updated in place");
    }
}

#[test]
fn batch_set_custom_per_format() {
    let (_dir, pngs) = work_dir(&[("photo.png", "a.png"), ("photo.png", "b.png")]);
    run_ime().arg(&pngs).arg("--set").arg(r#"{"custom": {"PngText": {"batch": "png"}}}"#).assert().success();
    for name in ["a.png", "b.png"] {
        assert_eq!(read_json(&pngs.join(name))["custom"]["PngText"]["batch"], Value::String("png".to_string()), "{name}");
    }
    let (_dir, jpgs) = work_dir(&[("photo.jpg", "a.jpg"), ("photo.jpg", "b.jpg")]);
    run_ime().arg(&jpgs).arg("--set").arg(r#"{"custom": {"UserComment": {"batch": "jpg"}}}"#).assert().success();
    for name in ["a.jpg", "b.jpg"] {
        assert_eq!(read_json(&jpgs.join(name))["custom"]["UserComment"]["batch"], Value::String("jpg".to_string()), "{name}");
    }
}

#[test]
fn batch_set_reports_bad_file_and_continues() {
    let (_dir, root) = work_dir(&[("photo.png", "good.png"), ("corrupt.jpg", "bad.jpg")]);
    let assert = run_ime().arg(&root).arg("--set").arg(r#"{"custom": {"PngText": {"k": "v"}}}"#).assert().failure().code(1).stdout(predicate::str::is_empty());
    let stderr = String::from_utf8_lossy(&assert.get_output().stderr);
    let lines: Vec<&str> = stderr.lines().collect();
    assert_eq!(lines.len(), 3, "{stderr}");
    assert!(lines[0].starts_with("[1/2] ERROR ") && lines[0].contains("bad.jpg"), "first line: {}", lines[0]);
    assert!(lines[1].starts_with("[2/2] OK ") && lines[1].contains("good.png"), "second line: {}", lines[1]);
    assert_eq!(lines[2], "Done: 1/2 succeeded, 1 errors");
    assert_eq!(read_json(&root.join("good.png"))["custom"]["PngText"]["k"], Value::String("v".to_string()), "good file must still be updated");
}

#[test]
fn batch_set_recursive_with_invalid_payload_touches_nothing() {
    let (_dir, root) = work_dir(&[("photo.png", "a.png"), ("photo.jpg", "sub/b.jpg")]);
    let before_a = std::fs::read(root.join("a.png")).unwrap();
    let before_b = std::fs::read(root.join("sub/b.jpg")).unwrap();
    run_ime().arg(&root).arg("--recursive").arg("--set").arg("{oops").assert().failure().code(1).stdout(predicate::str::is_empty());
    assert_eq!(std::fs::read(root.join("a.png")).unwrap(), before_a);
    assert_eq!(std::fs::read(root.join("sub/b.jpg")).unwrap(), before_b);
}

#[test]
fn batch_wipe_empties_every_file() {
    let (_dir, root) = work_dir(&[("photo.png", "a.png"), ("photo.webp", "b.webp")]);
    run_ime().arg(&root).arg("--wipe").assert().success().stdout(predicate::str::is_empty()).stderr(predicate::str::contains("Done: 2/2 succeeded, 0 errors"));
    for name in ["a.png", "b.webp"] {
        assert_eq!(read_json(&root.join(name)), Value::Object(Default::default()), "{name} must be wiped");
    }
}

#[test]
fn batch_dry_run_prints_would_be_results_without_touching_disk() {
    let (_dir, root) = work_dir(&[("photo.png", "a.png"), ("photo.jpg", "b.jpg")]);
    let before: Vec<Vec<u8>> = ["a.png", "b.jpg"].iter().map(|name| std::fs::read(root.join(name)).unwrap()).collect();
    let mut cmd = run_ime();
    let assert = cmd.arg(&root).arg("--set").arg(r#"{"exif": {"Make": "Preview"}}"#).arg("--dry-run").assert().success();
    let output = assert.get_output();
    assert!(output.stderr.is_empty(), "stderr must be empty: {:?}", String::from_utf8_lossy(&output.stderr));
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value[key(&root, "a.png")]["exif"]["Make"], Value::String("Preview".to_string()));
    assert_eq!(value[key(&root, "b.jpg")]["exif"]["Make"], Value::String("Preview".to_string()));
    for (name, bytes) in ["a.png", "b.jpg"].iter().zip(before.iter()) {
        assert_eq!(&std::fs::read(root.join(name)).unwrap(), bytes, "{name} must be byte-identical");
    }
}

#[test]
fn dry_run_single_file_leaves_everything_untouched() {
    let (dir, root) = work_dir(&[("photo.jpg", "photo.jpg")]);
    let path = root.join("photo.jpg");
    let before = std::fs::read(&path).unwrap();
    let assert = run_ime().arg(&path).arg("--set").arg(r#"{"exif": {"Make": "Ghost"}, "custom": {"UserComment": {"rating": null}}}"#).arg("--dry-run").assert().success();
    let output = assert.get_output();
    assert!(output.stderr.is_empty(), "stderr must be empty: {:?}", String::from_utf8_lossy(&output.stderr));
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["exif"]["Make"], Value::String("Ghost".to_string()));
    let comment = value["custom"]["UserComment"].as_object().unwrap();
    assert!(!comment.contains_key("rating"), "deleted key must be gone from the preview");
    assert_eq!(comment["project"], Value::String("stage1".to_string()), "untouched keys stay in the preview");
    assert_eq!(std::fs::read(&path).unwrap(), before, "file must be byte-identical");
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1, "no temp files may be left behind");

    let assert = run_ime().arg(&path).arg("--wipe").arg("--dry-run").assert().success();
    let value: Value = serde_json::from_slice(&assert.get_output().stdout).unwrap();
    assert_eq!(value, Value::Object(Default::default()), "wiped preview must be empty");
    assert_eq!(std::fs::read(&path).unwrap(), before, "file must still be byte-identical");
}

#[test]
fn set_stdin_and_file_payloads_match_inline() {
    for (name, inner) in [("photo.png", "PngText"), ("photo.jpg", "UserComment"), ("photo.webp", "UserComment")] {
        let (_dir, root) = work_dir(&[(name, "img")]);
        let path = root.join("img");
        run_ime().arg(&path).arg("--set").arg("-").write_stdin(format!(r#"{{"custom": {{"{inner}": {{"via_stdin": "yes"}}}}}}"#)).assert().success();
        assert_eq!(read_json(&path)["custom"][inner]["via_stdin"], Value::String("yes".to_string()), "{name}: --set - must apply");
    }

    let (_dir, root) = work_dir(&[("photo.png", "img.png")]);
    let payload = root.join("tags.json");
    std::fs::write(&payload, "{custom: {PngText: {from_file: 7,},},}").unwrap();
    let at = format!("@{}", payload.display());
    run_ime().arg(root.join("img.png")).arg("--set").arg(&at).assert().success();
    // Chunk text is text: the JSON number round-trips as its string form.
    assert_eq!(read_json(&root.join("img.png"))["custom"]["PngText"]["from_file"], Value::String("7".to_string()), "JSON5 from @file must apply");

    // `--set -` payloads also work in batch mode: one payload, every file.
    let (_dir, root) = work_dir(&[("photo.jpg", "a.jpg"), ("photo.jpg", "b.jpg")]);
    run_ime().arg(&root).arg("--set").arg("-").write_stdin(r#"{"custom": {"UserComment": {"shared": 1}}}"#).assert().success();
    for name in ["a.jpg", "b.jpg"] {
        assert_eq!(read_json(&root.join(name))["custom"]["UserComment"]["shared"], json!(1), "{name}");
    }
}

#[test]
fn set_payload_file_errors_are_runtime_errors() {
    let (_dir, root) = work_dir(&[("photo.png", "a.png")]);
    run_ime().arg(root.join("a.png")).arg("--set").arg("@does-not-exist.json").assert().failure().code(1).stdout(predicate::str::is_empty());
}

#[test]
fn stdin_write_without_output_goes_to_stdout() {
    let (_dir, root) = work_dir(&[("photo.png", "in.png")]);
    let input = std::fs::read(root.join("in.png")).unwrap();
    let assert = run_ime().arg("-").arg("--set").arg(r#"{"custom": {"PngText": {"piped": "yes"}}}"#).write_stdin(input).assert().success();
    let stdout = assert.get_output().stdout.clone();
    assert!(stdout.starts_with(&[0x89, 0x50, 0x4E, 0x47]), "stdout must be PNG image bytes");
    let roundtrip = root.join("roundtrip.png");
    std::fs::write(&roundtrip, &stdout).unwrap();
    assert_eq!(read_json(&roundtrip)["custom"]["PngText"]["piped"], Value::String("yes".to_string()));
    assert!(!root.join("-").exists(), "no file named '-' may be created");
    assert_eq!(std::fs::read(root.join("in.png")).unwrap(), std::fs::read(fixture("photo.png")).unwrap(), "no input file to modify; fixtures stay pristine");
}

#[test]
fn usage_errors_for_stage3_combinations() {
    let (_dir, root) = work_dir(&[("photo.png", "a.png")]);
    let file = root.join("a.png");
    // Double stdin: <file> - together with --set -.
    run_ime().arg("-").arg("--set").arg("-").write_stdin("{}").assert().failure().code(2);
    // Two --set - occurrences.
    run_ime().arg(&file).arg("--set").arg("-").arg("--set").arg("-").write_stdin("{}").assert().failure().code(2);
    // --output with --recursive (even on a single file) or with a directory.
    run_ime().arg(&file).arg("--set").arg("{}").arg("--output").arg("x.png").arg("--recursive").assert().failure().code(2);
    run_ime().arg(&root).arg("--set").arg("{}").arg("--output").arg("x.png").assert().failure().code(2);
    // Stdin <file> with --recursive.
    run_ime().arg("-").arg("--recursive").write_stdin(Vec::new()).assert().failure().code(2);
    // --dry-run without --set/--wipe, and together with --output.
    run_ime().arg(&file).arg("--dry-run").assert().failure().code(2);
    run_ime().arg(&file).arg("--set").arg("{}").arg("--dry-run").arg("--output").arg("x.png").assert().failure().code(2);
    // --recursive on a single file is accepted (a quiet no-op).
    run_ime().arg(&file).arg("--recursive").assert().success();
}
