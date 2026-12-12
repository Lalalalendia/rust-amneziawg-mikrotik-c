use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr};

use awg_proxy_rust::config::endpoint::{Host, ListenEndpoint, PortRange, RemoteEndpoint};
use awg_proxy_rust::config::error::ErrorKind;
use awg_proxy_rust::config::general::{GeneralConfig, LogLevel, Mode, SourcePort};
use awg_proxy_rust::config::input::ConfigInput;
use awg_proxy_rust::config::number::{NumberRange, boolean, range, signed, unsigned};
use awg_proxy_rust::config::profile::ProfileNumbers;

fn snapshot(items: &[(&str, &str)]) -> BTreeMap<String, String> {
    items
        .iter()
        .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
        .collect()
}

fn general_items() -> BTreeMap<String, String> {
    snapshot(&[("AWG_LISTEN", ":51820"), ("AWG_REMOTE", "example.test:443")])
}

fn profile_items() -> BTreeMap<String, String> {
    snapshot(&[
        ("AWG_JC", "0"),
        ("AWG_JMIN", "0"),
        ("AWG_JMAX", "0"),
        ("AWG_S1", "12"),
        ("AWG_S2", "12"),
        ("AWG_H1", "1"),
        ("AWG_H2", "2"),
        ("AWG_H3", "3"),
        ("AWG_H4", "4"),
    ])
}

#[test]
fn signed_boundaries_and_full_input() {
    assert_eq!(signed("x", "-2147483648"), Ok(i32::MIN));
    assert_eq!(signed("x", "2147483647"), Ok(i32::MAX));
    assert_eq!(signed("x", "0002"), Ok(2));
    for value in ["2147483648", "-2147483649", "999999999999999999999"] {
        assert_eq!(signed("x", value).unwrap_err().kind, ErrorKind::OutOfRange);
    }
    for value in ["", "-", "+1", " 1", "1 ", "1x", "--1", "١"] {
        assert_eq!(signed("x", value).unwrap_err().kind, ErrorKind::Invalid);
    }
}

#[test]
fn unsigned_and_range_boundaries() {
    assert_eq!(unsigned("x", "4294967295"), Ok(u32::MAX));
    assert!(unsigned("x", "4294967296").is_err());
    assert!(unsigned("x", "-1").is_err());
    assert_eq!(
        range("x", "1-4294967295"),
        Ok(NumberRange {
            low: 1,
            high: u32::MAX
        })
    );
    assert_eq!(range("x", "4"), Ok(NumberRange { low: 4, high: 4 }));
    for value in ["", "-1", "2-1", "1-", "1-2-3", "1x", "x"] {
        assert!(range("x", value).is_err());
    }
}

#[test]
fn boolean_supported_forms() {
    for value in ["on", "ON", "true", "Yes", "1", "-1", "2"] {
        assert_eq!(boolean("x", value), Ok(true));
    }
    for value in ["off", "OFF", "false", "no", "0"] {
        assert_eq!(boolean("x", value), Ok(false));
    }
    for value in ["", "typo", "yesterday", "1x", "2147483648"] {
        assert!(boolean("x", value).is_err());
    }
}

#[test]
fn input_distinguishes_empty_and_absent() {
    let values = snapshot(&[("EMPTY", ""), ("ZERO", "0")]);
    let input = ConfigInput::new(&values);
    assert_eq!(input.raw("EMPTY"), Some(""));
    assert_eq!(input.optional("EMPTY"), None);
    assert_eq!(input.raw("ABSENT"), None);
    assert_eq!(input.integer("EMPTY", 7), Ok(7));
    assert_eq!(input.integer("ZERO", 7), Ok(0));
    assert_eq!(
        input.required("EMPTY").unwrap_err().kind,
        ErrorKind::Missing
    );
}

#[test]
fn listen_literals_and_wildcard() {
    assert_eq!(
        ListenEndpoint::parse(":51820").unwrap().address,
        IpAddr::V4(Ipv4Addr::UNSPECIFIED)
    );
    assert_eq!(ListenEndpoint::parse("127.0.0.1:0").unwrap().port, 0);
    assert!(
        ListenEndpoint::parse("[::1]:65535")
            .unwrap()
            .address
            .is_ipv6()
    );
    for value in [
        "localhost:1",
        "invalid:1",
        "2001:db8::1:443",
        "[::1:443",
        "[::1]443",
        "[::1]:",
        ":65536",
        ":1,2",
        "[127.0.0.1]:1",
    ] {
        assert!(ListenEndpoint::parse(value).is_err(), "{value}");
    }
}

#[test]
fn remote_hostnames_and_ranges() {
    let remote = RemoteEndpoint::parse("example.test:443,6000-6100,443").unwrap();
    assert_eq!(remote.host, Host::Dns("example.test".to_owned()));
    assert_eq!(
        remote.ports,
        vec![
            PortRange {
                low: 443,
                high: 443
            },
            PortRange {
                low: 6000,
                high: 6100
            },
            PortRange {
                low: 443,
                high: 443
            },
        ]
    );
    assert!(matches!(
        RemoteEndpoint::parse("[2001:db8::1]:443").unwrap().host,
        Host::Ip(IpAddr::V6(_))
    ));
    assert!(matches!(
        RemoteEndpoint::parse("192.0.2.1:1").unwrap().host,
        Host::Ip(IpAddr::V4(_))
    ));
    assert!(RemoteEndpoint::parse("example.test.:65535").is_ok());
}

#[test]
fn remote_rejects_malformed_and_bounds_port_ranges() {
    for value in [
        "h:0",
        "h:70000",
        "h:6800-6085",
        "h:443,",
        "h:,443",
        "h:443,,8080",
        "h:a-b",
        "h:443-",
        "h:443 ,8080",
        ":443",
        "bad host:1",
        "[name]:1",
        "2001:db8::1:443",
        "999.0.0.1:443",
    ] {
        assert!(RemoteEndpoint::parse(value).is_err(), "{value}");
    }
    let accepted = format!("h:{}", ["1"; 32].join(","));
    let rejected = format!("h:{}", ["1"; 33].join(","));
    assert_eq!(RemoteEndpoint::parse(&accepted).unwrap().ports.len(), 32);
    assert!(RemoteEndpoint::parse(&rejected).is_err());
}

#[test]
fn general_defaults() {
    let config = GeneralConfig::parse(&ConfigInput::new(&general_items())).unwrap();
    assert_eq!(config.mode, Mode::Normal);
    assert_eq!(config.source_port, SourcePort::Random);
    assert_eq!(config.timeout_seconds, 60);
    assert_eq!(config.dns_refresh_seconds, 60);
    assert_eq!(config.family_delay_ms, 250);
    assert_eq!(config.state_file, "/etc/awg-proxy.state");
    assert_eq!(config.log_level, LogLevel::Info);
    assert_eq!(config.stats_seconds, 0);
    assert_eq!(config.dns_server, None);
}

#[test]
fn general_overrides_and_clamps() {
    let mut values = general_items();
    values.extend(snapshot(&[
        ("AWG_MODE", "server"),
        ("AWG_SRC_PORT", "auto"),
        ("AWG_DNS_REFRESH", "-1"),
        ("AWG_HE_DELAY", "5001"),
        ("AWG_STATE_FILE", ""),
        ("AWG_LOG_LEVEL", "debug"),
        ("AWG_STATS", "5"),
        ("AWG_DNS", "192.0.2.53"),
        ("AWG_TIMEOUT", "90"),
    ]));
    let config = GeneralConfig::parse(&ConfigInput::new(&values)).unwrap();
    assert_eq!(config.mode, Mode::Server);
    assert_eq!(config.source_port, SourcePort::CopyClient);
    assert_eq!(config.dns_refresh_seconds, 0);
    assert_eq!(config.family_delay_ms, 5000);
    assert!(config.state_file.is_empty());
    assert_eq!(config.log_level, LogLevel::Debug);
    assert_eq!(config.stats_seconds, 5);
    assert_eq!(config.timeout_seconds, 90);
    assert_eq!(config.dns_server, Some("192.0.2.53".parse().unwrap()));
}

#[test]
fn general_errors_do_not_echo_input() {
    let mut values = general_items();
    for (field, value) in [
        ("AWG_MODE", "secret-marker"),
        ("AWG_SRC_PORT", "65536"),
        ("AWG_DNS", "192.0.2.53\nsecret-marker"),
        ("AWG_LOG_LEVEL", "secret-marker"),
    ] {
        values.insert(field.to_owned(), value.to_owned());
        let error = GeneralConfig::parse(&ConfigInput::new(&values)).unwrap_err();
        assert_eq!(error.field, field);
        assert!(!format!("{error} {error:?}").contains("secret-marker"));
        values.remove(field);
    }
    values.remove("AWG_REMOTE");
    assert_eq!(
        GeneralConfig::parse(&ConfigInput::new(&values))
            .unwrap_err()
            .kind,
        ErrorKind::Missing
    );
}

#[test]
fn profile_defaults_and_required_fields() {
    let mut values = profile_items();
    let profile = ProfileNumbers::parse(&ConfigInput::new(&values)).unwrap();
    assert_eq!(profile.padding, [12, 12, 0, 0]);
    assert_eq!(profile.headers[3], NumberRange { low: 4, high: 4 });
    assert_eq!(profile.junk_count, 0);
    assert!(!profile.random_trailers);
    assert!(!profile.disable_cookies);
    for field in [
        "AWG_JC", "AWG_JMIN", "AWG_JMAX", "AWG_S1", "AWG_S2", "AWG_H1", "AWG_H2", "AWG_H3",
        "AWG_H4",
    ] {
        let saved = values.remove(field).unwrap();
        let error = ProfileNumbers::parse(&ConfigInput::new(&values)).unwrap_err();
        assert_eq!(error.field, field);
        assert_eq!(error.kind, ErrorKind::Missing);
        values.insert(field.to_owned(), saved);
    }
}

#[test]
fn profile_overrides_are_raw_not_cross_validated() {
    let mut values = profile_items();
    values.extend(snapshot(&[
        ("AWG_S3", "16"),
        ("AWG_S4", "24"),
        ("AWG_H1", "1-100"),
        ("AWG_RANDOM_TRAILERS", "on"),
        ("AWG_DISABLE_COOKIES", "true"),
    ]));
    let profile = ProfileNumbers::parse(&ConfigInput::new(&values)).unwrap();
    assert_eq!(profile.padding, [12, 12, 16, 24]);
    assert_eq!(profile.headers[0], NumberRange { low: 1, high: 100 });
    assert!(profile.random_trailers);
    assert!(profile.disable_cookies);
    // Overlap with other ranges remains unvalidated until M02C.
    values.insert("AWG_H1".to_owned(), "100-1".to_owned());
    assert!(ProfileNumbers::parse(&ConfigInput::new(&values)).is_err());
}
