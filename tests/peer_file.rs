use std::fs::{File, OpenOptions, remove_file};
use std::io::{Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use awg_proxy_rust::config::error::ErrorKind;
use awg_proxy_rust::config::peer_file::read_peer_file;

static NEXT: AtomicU64 = AtomicU64::new(0);

struct Fixture {
    path: PathBuf,
    file: File,
}

impl Fixture {
    fn new(contents: &[u8]) -> Self {
        let path = std::env::temp_dir().join(format!(
            "awg-peer-fixture-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&path)
            .unwrap();
        file.write_all(contents).unwrap();
        Self { path, file }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = remove_file(&self.path);
    }
}

#[test]
fn reads_from_start_and_redacts_values() {
    let mut fixture = Fixture::new(b"synthetic-content-marker");
    fixture.file.seek(SeekFrom::End(0)).unwrap();
    let loaded = read_peer_file("synthetic-path-marker", &mut fixture.file).unwrap();
    assert_eq!(loaded.contents().text, "synthetic-content-marker");
    assert_eq!(loaded.contents().path, "synthetic-path-marker");
    assert_eq!(format!("{loaded:?}"), "LoadedPeerFile([redacted])");
}

#[test]
fn accepts_exact_limit_and_empty_file() {
    for size in [0, 65_536] {
        let mut fixture = Fixture::new(&vec![b' '; size]);
        let loaded = read_peer_file("fixture", &mut fixture.file).unwrap();
        assert_eq!(loaded.contents().text.len(), size);
    }
}

#[test]
fn rejects_oversized_file_before_loading() {
    let mut fixture = Fixture::new(&vec![b'x'; 65_537]);
    let error = read_peer_file("secret-path", &mut fixture.file).unwrap_err();
    assert_eq!(error.field, "AWG_CLIENT_PUBS_FILE");
    assert_eq!(error.kind, ErrorKind::OutOfRange);
    assert!(!format!("{error} {error:?}").contains("secret-path"));
}

#[test]
fn rejects_invalid_utf8() {
    let mut fixture = Fixture::new(&[0xff, 0xfe]);
    let error = read_peer_file("fixture", &mut fixture.file).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Invalid);
}

#[cfg(unix)]
#[test]
fn rejects_directory_descriptor() {
    let mut file = File::open(std::env::temp_dir()).unwrap();
    let error = read_peer_file("directory-marker", &mut file).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Invalid);
    assert!(!format!("{error} {error:?}").contains("directory-marker"));
}
