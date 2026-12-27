use core_downloader::{inspect_torrent_bytes, validate_selected_files};

/// Builds a minimal valid multi-file BitTorrent v1 `.torrent` byte fixture.
fn make_multifile_torrent_fixture() -> Vec<u8> {
    let pieces = vec![0xABu8; 20];
    let mut buf = Vec::new();
    buf.extend_from_slice(b"d");
    buf.extend_from_slice(b"4:infod");
    buf.extend_from_slice(b"5:filesl");
    // File 0: docs/readme.md (120 bytes)
    buf.extend_from_slice(b"d6:lengthi120e4:pathl4:docs9:readme.mdee");
    // File 1: bin/tachyon (4096 bytes)
    buf.extend_from_slice(b"d6:lengthi4096e4:pathl3:bin7:tachyonee");
    buf.extend_from_slice(b"e"); // end files list
    buf.extend_from_slice(b"4:name14:tachyon-bundle");
    buf.extend_from_slice(b"12:piece lengthi16384e");
    buf.extend_from_slice(b"6:pieces20:");
    buf.extend_from_slice(&pieces);
    buf.extend_from_slice(b"ee"); // end info dict & root dict
    buf
}

#[test]
fn inspect_multifile_torrent_and_validate_selection() {
    let bytes = make_multifile_torrent_fixture();
    let meta = inspect_torrent_bytes(&bytes).unwrap();

    assert_eq!(meta.name, "tachyon-bundle");
    assert_eq!(meta.total_size, 120 + 4096);
    assert_eq!(meta.files.len(), 2);
    assert_eq!(meta.files[0].path, "docs/readme.md");
    assert_eq!(meta.files[0].size, 120);
    assert_eq!(meta.files[1].path, "bin/tachyon");
    assert_eq!(meta.files[1].size, 4096);
    assert_eq!(meta.info_hash.len(), 40);

    assert!(validate_selected_files(&meta, &[1]).is_ok());
    assert!(validate_selected_files(&meta, &[0, 1]).is_ok());
    assert!(validate_selected_files(&meta, &[2]).is_err());
}
