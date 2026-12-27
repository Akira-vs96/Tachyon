use std::fs::{self, File};
use std::io::Write;
use std::path::Path;

use core_extractor::{compute_sha256, extract_atomic, ExtractError};
use core_state::ChecksumSpec;
use flate2::write::GzEncoder;
use flate2::Compression;
use zip::write::SimpleFileOptions;
use zip::ZipWriter;

fn create_zip(path: &Path, entries: &[(&str, &[u8])]) {
    let file = File::create(path).unwrap();
    let mut writer = ZipWriter::new(file);
    let opts = SimpleFileOptions::default();
    for (name, content) in entries {
        writer.start_file(*name, opts).unwrap();
        writer.write_all(content).unwrap();
    }
    writer.finish().unwrap();
}

#[test]
fn parallel_zip_extraction_nested_and_checksum() {
    let tmp = tempfile::tempdir().unwrap();
    let zip_path = tmp.path().join("bundle.zip");
    create_zip(
        &zip_path,
        &[
            ("bin/app", b"binary-content"),
            ("docs/readme.md", b"# Hello Tachyon"),
            ("config/default.toml", b"threads = 16\n"),
        ],
    );

    let sha = compute_sha256(&zip_path).unwrap();
    let dest = tmp.path().join("out");
    let res = extract_atomic(&zip_path, &dest, Some(&ChecksumSpec::Sha256(sha))).unwrap();
    assert_eq!(res.files.len(), 3);
    assert_eq!(fs::read(dest.join("bin/app")).unwrap(), b"binary-content");
    assert_eq!(fs::read(dest.join("docs/readme.md")).unwrap(), b"# Hello Tachyon");
}

#[test]
fn tar_gz_and_tar_zst_extraction() {
    let tmp = tempfile::tempdir().unwrap();

    // .tar.gz
    let tgz = tmp.path().join("sample.tar.gz");
    {
        let file = File::create(&tgz).unwrap();
        let enc = GzEncoder::new(file, Compression::default());
        let mut builder = tar::Builder::new(enc);
        let data = b"hello from targz";
        let mut header = tar::Header::new_gnu();
        header.set_size(data.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        builder
            .append_data(&mut header, "nested/file.txt", &data[..])
            .unwrap();
        builder.into_inner().unwrap().finish().unwrap();
    }
    let out_gz = tmp.path().join("out_gz");
    extract_atomic(&tgz, &out_gz, None).unwrap();
    assert_eq!(
        fs::read_to_string(out_gz.join("nested/file.txt")).unwrap(),
        "hello from targz"
    );

    // .tar.zst
    let tzst = tmp.path().join("sample.tar.zst");
    {
        let file = File::create(&tzst).unwrap();
        let enc = zstd::stream::write::Encoder::new(file, 3).unwrap();
        let mut builder = tar::Builder::new(enc);
        let data = b"hello from tarzst";
        let mut header = tar::Header::new_gnu();
        header.set_size(data.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        builder
            .append_data(&mut header, "sub/data.txt", &data[..])
            .unwrap();
        let enc = builder.into_inner().unwrap();
        enc.finish().unwrap();
    }
    let out_zst = tmp.path().join("out_zst");
    extract_atomic(&tzst, &out_zst, None).unwrap();
    assert_eq!(
        fs::read_to_string(out_zst.join("sub/data.txt")).unwrap(),
        "hello from tarzst"
    );
}

#[test]
fn zip_slip_is_blocked_and_staging_cleaned() {
    let tmp = tempfile::tempdir().unwrap();
    let malicious = tmp.path().join("evil.zip");
    create_zip(
        &malicious,
        &[("safe.txt", b"ok"), ("../../evil.txt", b"pwned")],
    );

    let dest = tmp.path().join("extract_here");
    let err = extract_atomic(&malicious, &dest, None).unwrap_err();
    assert!(matches!(err, ExtractError::ZipSlip { .. }));
    assert!(!dest.exists());
    assert!(!tmp.path().join("evil.txt").exists());
    // Ensure no leftover staging directories exist.
    let leftovers: Vec<_> = fs::read_dir(tmp.path())
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().starts_with(".tachyon-staging-"))
        .collect();
    assert!(leftovers.is_empty());
}

#[test]
fn rollback_preserves_existing_dest_on_corrupt_archive() {
    let tmp = tempfile::tempdir().unwrap();
    let dest = tmp.path().join("existing");
    fs::create_dir_all(&dest).unwrap();
    fs::write(dest.join("keep.txt"), b"original").unwrap();

    let corrupt = tmp.path().join("broken.zip");
    fs::write(&corrupt, b"PK\x03\x04not-a-real-zip").unwrap();

    let err = extract_atomic(&corrupt, &dest, None).unwrap_err();
    assert!(matches!(err, ExtractError::CorruptArchive(_)));
    assert_eq!(fs::read_to_string(dest.join("keep.txt")).unwrap(), "original");
}

#[test]
fn checksum_mismatch_fails_without_extracting() {
    let tmp = tempfile::tempdir().unwrap();
    let zip_path = tmp.path().join("pkg.zip");
    create_zip(&zip_path, &[("file.txt", b"abc")]);

    let dest = tmp.path().join("dest");
    let err = extract_atomic(
        &zip_path,
        &dest,
        Some(&ChecksumSpec::Sha256("0".repeat(64))),
    )
    .unwrap_err();
    assert!(matches!(err, ExtractError::ChecksumMismatch { .. }));
    assert!(!dest.exists());
}
