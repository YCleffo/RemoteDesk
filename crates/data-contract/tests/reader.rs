use remotedesk_data_contract::*;
use sha2::{Digest, Sha256};
use std::{
    fs::OpenOptions,
    io::{self, Cursor, Read, Write},
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

fn transfer(data: &[u8]) -> Transfer {
    let mut t = Transfer::new(Offer::File {
        direction: Direction::BrowserToDevice,
        name: "fixture.bin".into(),
        size: data.len() as u64,
        sha256: format!("{:x}", Sha256::digest(data)),
    })
    .unwrap();
    t.approve().unwrap();
    t
}

#[test]
fn verifies_exact_input_and_empty_file() {
    for data in [vec![], vec![7; MAX_CHUNK_BYTES as usize * 2 + 9]] {
        let mut t = transfer(&data);
        t.verify_reader(&mut Cursor::new(&data), || false).unwrap();
        assert_eq!(t.state(), State::Completed);
        assert_eq!(t.received(), data.len() as u64);
    }
}

#[test]
fn rejects_truncated_extended_and_corrupt_input() {
    for (bytes, expected) in [
        (&b"ab"[..], VerifyReadError::Length),
        (&b"abcd"[..], VerifyReadError::Length),
        (&b"abd"[..], VerifyReadError::Contract(Invalid::Digest)),
    ] {
        let mut t = transfer(b"abc");
        assert_eq!(
            t.verify_reader(&mut Cursor::new(bytes), || false),
            Err(expected)
        );
        assert_eq!(t.state(), State::Failed);
        assert!(t.verify_reader(&mut Cursor::new(b"abc"), || false).is_err());
    }
}

#[test]
fn cancellation_and_io_error_are_terminal() {
    let data = vec![1; MAX_CHUNK_BYTES as usize + 4];
    let mut t = transfer(&data);
    let mut calls = 0;
    assert_eq!(
        t.verify_reader(&mut Cursor::new(&data), || {
            calls += 1;
            calls > 1
        }),
        Err(VerifyReadError::Cancelled)
    );
    assert_eq!(t.received(), MAX_CHUNK_BYTES);
    assert_eq!(t.state(), State::Cancelled);
    struct Broken;
    impl Read for Broken {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::Error::other("fixture"))
        }
    }
    let mut t = transfer(b"abc");
    assert_eq!(
        t.verify_reader(&mut Broken, || false),
        Err(VerifyReadError::Io)
    );
    assert_eq!(t.state(), State::Failed);
}

#[test]
fn rejects_unapproved_and_clipboard_without_reading() {
    let mut t = Transfer::new(Offer::File {
        direction: Direction::BrowserToDevice,
        name: "a.txt".into(),
        size: 0,
        sha256: format!("{:x}", Sha256::digest([])),
    })
    .unwrap();
    assert_eq!(
        t.verify_reader(&mut Cursor::new([]), || false),
        Err(VerifyReadError::Contract(Invalid::Transition))
    );
    let mut text = Transfer::new(Offer::ClipboardText {
        direction: Direction::BrowserToDevice,
        size: 0,
        sha256: format!("{:x}", Sha256::digest([])),
    })
    .unwrap();
    text.approve().unwrap();
    assert_eq!(
        text.verify_reader(&mut Cursor::new([]), || false),
        Err(VerifyReadError::Contract(Invalid::Transition))
    );
    assert_eq!(text.state(), State::Approved);
}

struct TempFile(PathBuf);
impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

#[test]
fn verifies_real_synthetic_file_without_modifying_it() {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let path = std::env::temp_dir().join(format!(
        "remotedesk-verify-{}-{}.bin",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .unwrap();
    let cleanup = TempFile(path);
    let data = vec![23; MAX_CHUNK_BYTES as usize + 17];
    file.write_all(&data).unwrap();
    drop(file);
    let mut file = std::fs::File::open(&cleanup.0).unwrap();
    let mut t = transfer(&data);
    t.verify_reader(&mut file, || false).unwrap();
    assert_eq!(t.state(), State::Completed);
    drop(file);
    assert_eq!(std::fs::read(&cleanup.0).unwrap(), data);
}
