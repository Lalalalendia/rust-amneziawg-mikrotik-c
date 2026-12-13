use std::collections::BTreeMap;
use std::fmt::Write as _;

use awg_proxy_rust::config::endpoint::{Host, ListenEndpoint, RemoteEndpoint};
use awg_proxy_rust::config::general::Mode;
use awg_proxy_rust::config::input::ConfigInput;
use awg_proxy_rust::config::keys::KeyInputs;
use base64::{Engine as _, engine::general_purpose::STANDARD};

fn listen(input: &str) -> String {
    match ListenEndpoint::parse(input) {
        Ok(endpoint) => format!("ok|{}|{}", endpoint.address, endpoint.port),
        Err(_) => "reject".to_owned(),
    }
}

fn remote(input: &str) -> String {
    let Ok(endpoint) = RemoteEndpoint::parse(input) else {
        return "reject".to_owned();
    };
    let host = match endpoint.host {
        Host::Ip(address) => address.to_string(),
        Host::Dns(name) => name,
    };
    let total: u32 = endpoint
        .ports
        .iter()
        .map(|port| u32::from(port.high) - u32::from(port.low) + 1)
        .sum();
    let mut output = format!("ok|{host}|{total}");
    for port in endpoint.ports {
        write!(output, "|{}-{}", port.low, port.high).unwrap();
    }
    output
}

fn key(input: &str) -> String {
    let values = BTreeMap::from([
        ("AWG_SERVER_PUB".to_owned(), input.to_owned()),
        ("AWG_CLIENT_PUB".to_owned(), STANDARD.encode([2; 32])),
    ]);
    let Ok(keys) = KeyInputs::parse(&ConfigInput::new(&values), Mode::Normal) else {
        return "reject".to_owned();
    };
    let mut output = "ok|".to_owned();
    for byte in keys.server.as_bytes() {
        write!(output, "{byte:02x}").unwrap();
    }
    output
}

#[test]
fn shared_configuration_input_cases() {
    let fixture = include_str!("fixtures/config_inputs.tsv");
    let mut count = 0;
    for line in fixture.lines().skip(1) {
        let row: [&str; 5] = line.split('\t').collect::<Vec<_>>().try_into().unwrap();
        let actual = match row[1] {
            "L" => listen(row[2]),
            "R" => remote(row[2]),
            "K" => key(row[2]),
            other => panic!("unknown fixture kind: {other}"),
        };
        assert_eq!(actual, row[4], "{}", row[0]);
        count += 1;
    }
    assert_eq!(count, 54);
}
