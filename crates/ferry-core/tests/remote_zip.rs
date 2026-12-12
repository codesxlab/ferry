//! Looking inside a ZIP on a server: the directory is read from the end with byte ranges, only the files chosen are
//! fetched, names are made safe and every file is checked against its CRC-32.

mod support;

use std::io::Write;
use std::sync::atomic::Ordering;

use ferry_core::engine::Settings;
use ferry_core::remote_zip::{ZipEntry, open};
use support::{Options, Server, data, temp_dir};
use zip::write::SimpleFileOptions;

/// A ZIP with a big stored file, a deflated one in a folder, an unsafe name and an empty folder.
fn archive(big: &[u8]) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let stored = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    let deflated = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    zip.start_file("big.bin", stored).unwrap();
    zip.write_all(big).unwrap();
    zip.start_file("docs/readme.txt", deflated).unwrap();
    zip.write_all(&b"Ferry looks inside ZIP files.\n".repeat(100)).unwrap();
    zip.start_file("../../escape.txt", deflated).unwrap();
    zip.write_all(b"no").unwrap();
    zip.add_directory("empty/", stored).unwrap();
    zip.finish().unwrap().into_inner()
}

fn find<'a>(entries: &'a [ZipEntry], name: &str) -> &'a ZipEntry {
    entries.iter().find(|e| e.name == name).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn lists_and_unpacks_only_what_is_chosen() {
    let big = data(4 << 20, 9);
    let bytes = archive(&big);
    let total = bytes.len() as u64;
    let server = Server::start(bytes, Options { ranges: true, send_length: true, ..Options::default() }).await;
    let link = server.url("/files/sample.zip");
    let dest = temp_dir("remote-zip");
    let (entries, readme, served_after_listing) = {
        let dest = dest.clone();
        let state = server.state.clone();
        // A plain thread, as the app calls it: no Tokio runtime around.
        tokio::task::spawn_blocking(move || {
            std::thread::spawn(move || {
                let mut zip = open(&link, &Settings::default(), &[]).unwrap();
                assert_eq!(zip.name, "sample");
                let entries = zip.entries();
                let served = state.bytes_served.load(Ordering::SeqCst);
                let readme = zip.extract(find(&entries, "readme.txt"), &dest, |_| {}).unwrap();
                (entries, readme, served)
            })
            .join()
            .unwrap()
        })
        .await
        .unwrap()
    };
    // The unsafe name is left out; the folder is not a file.
    let mut names: Vec<String> =
        entries.iter().map(|e| [e.folders.clone(), vec![e.name.clone()]].concat().join("/")).collect();
    names.sort();
    assert_eq!(names, ["big.bin", "docs/readme.txt"]);
    assert!(entries.iter().all(|e| e.can_extract));
    assert_eq!(find(&entries, "big.bin").size, big.len() as u64);
    // Listing read the end of the file, not the 4 MB in front of it.
    assert!(served_after_listing < total / 4, "{served_after_listing} of {total}");
    assert_eq!(readme, dest.join("docs").join("readme.txt"));
    assert_eq!(std::fs::read(&readme).unwrap(), b"Ferry looks inside ZIP files.\n".repeat(100));
    assert!(server.state.bytes_served.load(Ordering::SeqCst) < total / 2, "the big file was not fetched");
    assert!(!dest.parent().unwrap().join("escape.txt").exists());
    std::fs::remove_dir_all(&dest).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_damaged_file_is_not_kept() {
    let big = data(256 << 10, 3);
    let mut bytes = archive(&big);
    // A byte in the middle of the stored file: the CRC-32 no longer matches.
    let at = bytes.windows(16).position(|w| w == &big[1000..1016]).unwrap();
    bytes[at] ^= 0xff;
    let server = Server::start(bytes, Options { ranges: true, send_length: true, ..Options::default() }).await;
    let link = server.url("/damaged.zip");
    let dest = temp_dir("remote-zip-damaged");
    let d = dest.clone();
    let result = tokio::task::spawn_blocking(move || {
        let mut zip = open(&link, &Settings::default(), &[]).unwrap();
        let entries = zip.entries();
        zip.extract(find(&entries, "big.bin"), &d, |_| {})
    })
    .await
    .unwrap();
    assert!(result.is_err());
    assert_eq!(std::fs::read_dir(&dest).unwrap().count(), 0, "nothing is left behind");
    std::fs::remove_dir_all(&dest).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_without_ranges_cannot_be_looked_into() {
    let server = Server::start(archive(b"x"), Options { ranges: false, send_length: true, ..Options::default() }).await;
    let link = server.url("/a.zip");
    let result = tokio::task::spawn_blocking(move || open(&link, &Settings::default(), &[]).map(|_| ())).await.unwrap();
    assert!(result.is_err());
}
