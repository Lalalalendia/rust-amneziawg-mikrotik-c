use std::collections::BTreeMap;

use awg_proxy_rust::config::error::ErrorKind;
use awg_proxy_rust::config::general::Mode;
use awg_proxy_rust::config::input::ConfigInput;
use awg_proxy_rust::config::keys::{KeyInputs, MAX_SERVER_PEERS, parse_peer_list};
use base64::{Engine as _, engine::general_purpose::STANDARD};

fn snapshot(items: &[(&str, &str)]) -> BTreeMap<String, String> {
    items
        .iter()
        .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
        .collect()
}

fn key(byte: u8) -> String {
    STANDARD.encode([byte; 32])
}

#[test]
fn normal_and_reverse_require_client_key() {
    let server = key(1);
    let values = snapshot(&[("AWG_SERVER_PUB", &server)]);
    for mode in [Mode::Normal, Mode::Reverse] {
        let error = KeyInputs::parse(&ConfigInput::new(&values), mode).unwrap_err();
        assert_eq!(error.field, "AWG_CLIENT_PUB");
        assert_eq!(error.kind, ErrorKind::Missing);
    }
}

#[test]
fn canonical_public_keys_and_unpadded_input() {
    let server = key(1);
    let client = key(2);
    let values = snapshot(&[
        ("AWG_SERVER_PUB", &server),
        ("AWG_CLIENT_PUB", client.trim_end_matches('=')),
    ]);
    let keys = KeyInputs::parse(&ConfigInput::new(&values), Mode::Normal).unwrap();
    assert_eq!(keys.server.as_bytes(), &[1; 32]);
    assert_eq!(keys.client.unwrap().as_bytes(), &[2; 32]);
}

#[test]
fn header_key_hex_base64_and_zero() {
    let server = key(1);
    let client = key(2);
    let hex = "Ab".repeat(32);
    let encoded = key(0xab);
    let zero = "00".repeat(32);
    for value in [&hex, &encoded] {
        let values = snapshot(&[
            ("AWG_SERVER_PUB", &server),
            ("AWG_CLIENT_PUB", &client),
            ("AWG_HEADER_PROTECTION_KEY", value),
        ]);
        let parsed = KeyInputs::parse(&ConfigInput::new(&values), Mode::Normal).unwrap();
        assert_eq!(parsed.header_protection.unwrap().as_bytes(), &[0xab; 32]);
    }
    let values = snapshot(&[
        ("AWG_SERVER_PUB", &server),
        ("AWG_CLIENT_PUB", &client),
        ("AWG_HEADER_PROTECTION_KEY", &zero),
    ]);
    let parsed = KeyInputs::parse(&ConfigInput::new(&values), Mode::Normal).unwrap();
    assert!(parsed.header_protection.is_none());
}

#[test]
fn server_peer_list_deduplicates_and_preserves_order() {
    let server = key(1);
    let first = key(2);
    let second = key(3);
    let list = format!("{first}, {second};\n{first}\t");
    let values = snapshot(&[("AWG_SERVER_PUB", &server), ("AWG_CLIENT_PUBS", &list)]);
    let keys = KeyInputs::parse(&ConfigInput::new(&values), Mode::Server).unwrap();
    assert!(keys.client.is_none());
    assert_eq!(keys.direct_peers.len(), 2);
    assert_eq!(keys.direct_peers[0].as_bytes(), &[2; 32]);
    assert_eq!(keys.direct_peers[1].as_bytes(), &[3; 32]);
}

#[test]
fn peer_file_is_retained_without_opening_it() {
    let server = key(1);
    let values = snapshot(&[
        ("AWG_SERVER_PUB", &server),
        ("AWG_CLIENT_PUBS_FILE", "/nonexistent/test-peer-list"),
    ]);
    let keys = KeyInputs::parse(&ConfigInput::new(&values), Mode::Server).unwrap();
    assert_eq!(keys.direct_peers_file, Some("/nonexistent/test-peer-list"));
    assert!(keys.direct_peers.is_empty());
    assert!(KeyInputs::parse(&ConfigInput::new(&values), Mode::Reverse).is_err());
}

#[test]
fn irrelevant_server_inputs_are_ignored_in_normal_mode() {
    let server = key(1);
    let client = key(2);
    let values = snapshot(&[
        ("AWG_SERVER_PUB", &server),
        ("AWG_CLIENT_PUB", &client),
        ("AWG_CLIENT_PUBS", "invalid"),
        ("AWG_CLIENT_PUBS_FILE", "/nonexistent"),
    ]);
    let parsed = KeyInputs::parse(&ConfigInput::new(&values), Mode::Normal).unwrap();
    assert!(parsed.direct_peers.is_empty());
    assert!(parsed.direct_peers_file.is_none());
}

#[test]
fn peer_count_and_input_size_are_bounded() {
    let list = (0..=u8::MAX).map(key).collect::<Vec<_>>().join(",");
    assert_eq!(
        parse_peer_list("AWG_CLIENT_PUBS", &list).unwrap().len(),
        MAX_SERVER_PEERS
    );
    let mut extra = [0; 32];
    extra[0] = 1;
    let overflow = format!("{list},{}", STANDARD.encode(extra));
    assert_eq!(
        parse_peer_list("AWG_CLIENT_PUBS", &overflow)
            .unwrap_err()
            .kind,
        ErrorKind::OutOfRange
    );
    let too_large = " ".repeat(65_537);
    assert!(parse_peer_list("AWG_CLIENT_PUBS", &too_large).is_err());
}

#[test]
fn malformed_keys_and_debug_output_never_echo_material() {
    let server = key(1);
    let client = key(2);
    let header = key(3);
    let invalid = [
        "secret-marker",
        "A",
        "A===",
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA!=",
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAB=",
    ];
    for value in invalid {
        let values = snapshot(&[("AWG_SERVER_PUB", &server), ("AWG_CLIENT_PUB", value)]);
        let error = KeyInputs::parse(&ConfigInput::new(&values), Mode::Normal).unwrap_err();
        assert_eq!(error.field, "AWG_CLIENT_PUB");
        assert_eq!(error.kind, ErrorKind::Invalid);
        assert_eq!(error.to_string(), "AWG_CLIENT_PUB: invalid value");
    }
    let values = snapshot(&[
        ("AWG_SERVER_PUB", &server),
        ("AWG_CLIENT_PUB", &client),
        ("AWG_HEADER_PROTECTION_KEY", &header),
    ]);
    let keys = KeyInputs::parse(&ConfigInput::new(&values), Mode::Normal).unwrap();
    let rendered = format!("{keys:?} {:?}", keys.header_protection);
    assert!(!rendered.contains(&server));
    assert!(!rendered.contains(&client));
    assert!(!rendered.contains(&header));
    assert!(rendered.contains("[redacted]"));
}
