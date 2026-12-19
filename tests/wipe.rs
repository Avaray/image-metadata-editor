mod common;

use predicates::prelude::*;
use serde_json::Value;

use common::{png_chunk_types, read_json, run_ime, work_copy};

#[test]
fn wipe_backup_keeps_original_bytes() {
    let (_dir, path) = work_copy("photo.jpg");
    let before = std::fs::read(&path).unwrap();
    run_ime().arg(&path).arg("--wipe").arg("--backup").assert().success();
    let mut bak = path.as_os_str().to_os_string();
    bak.push(".bak");
    assert_eq!(std::fs::read(std::path::PathBuf::from(bak)).unwrap(), before, ".bak must hold the pre-wipe bytes");
    assert_eq!(read_json(&path), Value::Object(Default::default()));
}

#[test]
fn wipe_empties_metadata() {
    for name in ["photo.png", "photo.jpg", "photo.webp", "ancillary.png", "extra.jpg", "meta.webp", "anim.webp"] {
        let (_dir, path) = work_copy(name);
        run_ime().arg(&path).arg("--wipe").assert().success().code(0).stdout(predicate::str::is_empty());
        assert_eq!(read_json(&path), Value::Object(Default::default()), "{name}: wiped file must read back empty");
    }
}

#[test]
fn wipe_preserves_image_data() {
    for (name, extract) in [("photo.png", common::png_idat as fn(&[u8]) -> Vec<u8>), ("ancillary.png", common::png_idat), ("photo.jpg", common::jpeg_scan), ("extra.jpg", common::jpeg_scan), ("photo.webp", common::webp_image_data), ("meta.webp", common::webp_image_data), ("anim.webp", common::webp_image_data)] {
        let (_dir, path) = work_copy(name);
        let before = extract(&std::fs::read(&path).unwrap());
        assert!(!before.is_empty(), "{name}: fixture must have image data");
        run_ime().arg(&path).arg("--wipe").assert().success();
        assert_eq!(extract(&std::fs::read(&path).unwrap()), before, "{name}: image data must be bit-identical");
    }
}

#[test]
fn wipe_png_keeps_only_critical_chunks() {
    let (_dir, path) = work_copy("ancillary.png");
    run_ime().arg(&path).arg("--wipe").assert().success();
    let bytes = std::fs::read(&path).unwrap();
    assert_eq!(common::png_chunk_types(&bytes), vec!["IHDR".to_string(), "tRNS".to_string(), "IDAT".to_string(), "IEND".to_string()]);
}

#[test]
fn wipe_png_keeps_trns_palette_transparency() {
    // Regression test for issue #1: --wipe dropped tRNS, turning transparent
    // palette pixels opaque black. tRNS holds transparency (image data),
    // so it must survive the wipe together with bit-identical IDAT.
    let (_dir, path) = work_copy("palette.png");
    let before = std::fs::read(&path).unwrap();
    assert!(common::png_chunk_types(&before).contains(&"tRNS".to_string()), "fixture must carry tRNS");
    run_ime().arg(&path).arg("--wipe").assert().success();
    let bytes = std::fs::read(&path).unwrap();
    assert!(common::png_chunk_types(&bytes).contains(&"tRNS".to_string()), "tRNS must survive --wipe: {:?}", common::png_chunk_types(&bytes));
    assert_eq!(common::png_idat(&bytes), common::png_idat(&before), "image data must be bit-identical");
}

#[test]
fn wipe_jpeg_removes_app_and_com_segments() {
    let (_dir, path) = work_copy("extra.jpg");
    assert!(common::jpeg_markers(&std::fs::read(&path).unwrap()).contains(&0xE0), "fixture must have APP0");
    run_ime().arg(&path).arg("--wipe").assert().success();
    for marker in common::jpeg_markers(&std::fs::read(&path).unwrap()) {
        assert!(!(0xE0..=0xEF).contains(&marker) && marker != 0xFE, "marker 0x{marker:02X} must be gone");
    }
}

#[test]
fn wipe_webp_removes_metadata_chunks_and_flags() {
    let (_dir, meta) = work_copy("meta.webp");
    run_ime().arg(&meta).arg("--wipe").assert().success();
    let bytes = std::fs::read(&meta).unwrap();
    let kinds: Vec<String> = common::webp_chunks(&bytes).into_iter().map(|(fourcc, _)| fourcc).collect();
    assert!(!kinds.contains(&"EXIF".to_string()) && !kinds.contains(&"ICCP".to_string()) && !kinds.contains(&"XMP ".to_string()), "metadata chunks must be gone: {kinds:?}");
    assert!(kinds.contains(&"VP8 ".to_string()) && kinds.contains(&"VP8X".to_string()), "image chunks must stay: {kinds:?}");
    assert_eq!(bytes[20] & 0x2C, 0, "VP8X metadata flags must be cleared");

    // Animation survives (frames are image data); only the EXIF flag clears.
    let (_dir, anim) = work_copy("anim.webp");
    run_ime().arg(&anim).arg("--wipe").assert().success();
    let bytes = std::fs::read(&anim).unwrap();
    let kinds: Vec<String> = common::webp_chunks(&bytes).into_iter().map(|(fourcc, _)| fourcc).collect();
    assert!(kinds.contains(&"ANMF".to_string()) && kinds.contains(&"ANIM".to_string()), "animation chunks must stay: {kinds:?}");
    assert_eq!(bytes[20], 0x02, "only the animation flag may remain");
}

#[test]
fn wipe_bare_files_is_a_noop() {
    for name in ["bare.png", "bare.jpg", "bare.webp"] {
        let (_dir, path) = work_copy(name);
        let before = std::fs::read(&path).unwrap();
        run_ime().arg(&path).arg("--wipe").assert().success();
        assert_eq!(std::fs::read(&path).unwrap(), before, "{name}: nothing to wipe, bytes must be identical");
    }
}

#[test]
fn wipe_with_output_leaves_original_untouched() {
    let (_dir, path) = work_copy("photo.jpg");
    let before = std::fs::read(&path).unwrap();
    let out = path.with_extension("wiped.jpg");
    run_ime().arg(&path).arg("--wipe").arg("--output").arg(&out).assert().success();
    assert_eq!(std::fs::read(&path).unwrap(), before, "original must be untouched");
    assert_eq!(read_json(&out), Value::Object(Default::default()));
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

fn fctl(seq: u32) -> Vec<u8> {
    let mut data = Vec::with_capacity(26);
    data.extend_from_slice(&seq.to_be_bytes());
    data.extend_from_slice(&1u32.to_be_bytes()); // width
    data.extend_from_slice(&1u32.to_be_bytes()); // height
    data.extend_from_slice(&0u32.to_be_bytes()); // x
    data.extend_from_slice(&0u32.to_be_bytes()); // y
    data.extend_from_slice(&1u16.to_be_bytes()); // delay numerator
    data.extend_from_slice(&30u16.to_be_bytes()); // delay denominator
    data.push(0); // dispose
    data.push(0); // blend
    png_chunk(b"fcTL", &data)
}

/// `photo.png` turned into a two-frame APNG: `acTL` + first `fcTL` before
/// `IDAT`, second `fcTL` + `fdAT` right after it.
fn crafted_apng() -> Vec<u8> {
    let base = std::fs::read(common::fixture("photo.png")).unwrap();
    let mut pos = 8;
    let (idat_start, idat_end) = loop {
        let len = u32::from_be_bytes(base[pos..pos + 4].try_into().unwrap()) as usize;
        if &base[pos + 4..pos + 8] == b"IDAT" {
            break (pos, pos + 12 + len);
        }
        pos += 12 + len;
    };
    let mut actl_data = 2u32.to_be_bytes().to_vec(); // num_frames
    actl_data.extend_from_slice(&0u32.to_be_bytes()); // num_plays
    let mut fdat_data = 2u32.to_be_bytes().to_vec(); // sequence number
    fdat_data.extend_from_slice(b"frame-data");
    let mut out = base[..idat_start].to_vec();
    out.extend_from_slice(&png_chunk(b"acTL", &actl_data));
    out.extend_from_slice(&fctl(0));
    out.extend_from_slice(&base[idat_start..idat_end]);
    out.extend_from_slice(&fctl(1));
    out.extend_from_slice(&png_chunk(b"fdAT", &fdat_data));
    out.extend_from_slice(&base[idat_end..]);
    out
}

#[test]
fn wipe_preserves_apng_animation_chunks() {
    let (_dir, path) = work_copy("photo.png");
    std::fs::write(&path, crafted_apng()).unwrap();

    run_ime().arg(&path).arg("--wipe").assert().success();

    let types = png_chunk_types(&std::fs::read(&path).unwrap());
    assert_eq!(types.iter().filter(|kind| kind.as_str() == "fcTL").count(), 2, "both frame control chunks must survive: {types:?}");
    for kept in ["acTL", "fdAT", "IDAT", "IEND"] {
        assert!(types.iter().any(|kind| kind == kept), "{kept} must survive wipe: {types:?}");
    }
    assert!(!types.iter().any(|kind| kind == "tEXt"), "metadata chunks must still be wiped: {types:?}");
}
