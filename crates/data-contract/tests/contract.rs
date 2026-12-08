use remotedesk_data_contract::*;
use serde::Deserialize;
use sha2::{Digest, Sha256};

#[derive(Deserialize)]
struct Case {
    name: String,
    offer: serde_json::Value,
    valid: bool,
}

#[test]
fn shared_metadata_cases() {
    let cases: Vec<Case> = serde_json::from_str(include_str!(
        "../../../packages/protocol/v1/data-offers.json"
    ))
    .unwrap();
    for case in cases {
        let result = serde_json::from_value::<Offer>(case.offer)
            .ok()
            .is_some_and(|o| o.validate().is_ok());
        assert_eq!(result, case.valid, "{}", case.name);
    }
}
fn digest(data: &[u8]) -> String {
    format!("{:x}", Sha256::digest(data))
}
fn file(data: &[u8]) -> Offer {
    Offer::File {
        direction: Direction::BrowserToDevice,
        name: "example.txt".into(),
        size: data.len() as u64,
        sha256: digest(data),
    }
}
#[test]
fn approval_order_and_integrity() {
    let data = vec![42; MAX_CHUNK_BYTES as usize + 1];
    let mut t = Transfer::new(file(&data)).unwrap();
    assert_eq!(t.chunk(0, &[42]), Err(Invalid::Transition));
    t.approve().unwrap();
    assert_eq!(t.approve(), Err(Invalid::Transition));
    assert_eq!(t.chunk(1, &[42]), Err(Invalid::Chunk));
    assert_eq!(t.chunk(0, &[]), Err(Invalid::Chunk));
    assert_eq!(t.chunk(0, &data), Err(Invalid::Chunk));
    t.chunk(0, &data[..MAX_CHUNK_BYTES as usize]).unwrap();
    assert_eq!(t.chunk(0, &[42]), Err(Invalid::Chunk));
    assert_eq!(t.begin_verification(), Err(Invalid::Transition));
    assert_eq!(t.chunk(MAX_CHUNK_BYTES, &[42, 42]), Err(Invalid::Chunk));
    assert_eq!(t.received(), MAX_CHUNK_BYTES);
    t.chunk(MAX_CHUNK_BYTES, &[42]).unwrap();
    t.begin_verification().unwrap();
    t.finish_verification().unwrap();
    assert_eq!(t.state(), State::Completed);
    assert_eq!(t.terminate(State::Cancelled), Err(Invalid::Transition));
}
#[test]
fn mismatch_and_empty_file() {
    let mut t = Transfer::new(file(b"abc")).unwrap();
    t.approve().unwrap();
    t.chunk(0, b"abd").unwrap();
    t.begin_verification().unwrap();
    assert_eq!(t.finish_verification(), Err(Invalid::Digest));
    assert_eq!(t.state(), State::Failed);
    assert_eq!(t.finish_verification(), Err(Invalid::Transition));
    let mut empty = Transfer::new(file(b"")).unwrap();
    empty.approve().unwrap();
    empty.begin_verification().unwrap();
    empty.finish_verification().unwrap();
    assert_eq!(empty.state(), State::Completed);
}
#[test]
fn terminal_states_cannot_resume() {
    for state in [State::Cancelled, State::Expired, State::Failed] {
        let mut t = Transfer::new(file(b"x")).unwrap();
        t.approve().unwrap();
        t.terminate(state).unwrap();
        assert_eq!(t.chunk(0, b"x"), Err(Invalid::Transition));
        assert_eq!(t.approve(), Err(Invalid::Transition));
        assert_eq!(t.state(), state);
    }
}
#[test]
fn clipboard_text_requires_utf8_single_block_and_no_nul() {
    let bytes = "Привет".as_bytes();
    let mut t = Transfer::new(Offer::ClipboardText {
        direction: Direction::DeviceToBrowser,
        size: bytes.len() as u64,
        sha256: digest(bytes),
    })
    .unwrap();
    t.approve().unwrap();
    assert_eq!(t.chunk(0, &bytes[..2]), Err(Invalid::Text));
    assert!(!valid_text(&[0xff]));
    assert!(!valid_text(b"hello\0world"));
    assert!(!valid_text(&vec![65; MAX_CLIPBOARD_BYTES as usize + 1]));
    t.chunk(0, bytes).unwrap();
    t.begin_verification().unwrap();
    t.finish_verification().unwrap();
    assert_eq!(t.state(), State::Completed);
}
#[test]
fn standard_hash_vector() {
    assert_eq!(
        digest(b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
}
