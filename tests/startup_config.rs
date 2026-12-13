use std::collections::BTreeMap;

use awg_proxy_rust::config::error::ErrorKind;
use awg_proxy_rust::config::general::Mode;
use awg_proxy_rust::config::input::ConfigInput;
use awg_proxy_rust::config::keys::PeerFileContents;
use awg_proxy_rust::config::profile_set::ProfileAdmission;
use awg_proxy_rust::config::startup::{RequestBudget, StartupAdmission, StartupConfig};
use awg_proxy_rust::config::validation::JunkBudget;
use base64::{Engine as _, engine::general_purpose::STANDARD};

fn key(value: u8) -> String {
    STANDARD.encode([value; 32])
}

fn values() -> BTreeMap<String, String> {
    let mut values: BTreeMap<String, String> = [
        ("AWG_LISTEN", ":51820"),
        ("AWG_REMOTE", "example.test:443"),
        ("AWG_JC", "3"),
        ("AWG_JMIN", "30"),
        ("AWG_JMAX", "500"),
        ("AWG_S1", "12"),
        ("AWG_S2", "12"),
        ("AWG_H1", "1"),
        ("AWG_H2", "2"),
        ("AWG_H3", "3"),
        ("AWG_H4", "4"),
    ]
    .into_iter()
    .map(|(field, value)| (field.to_owned(), value.to_owned()))
    .collect();
    values.insert("AWG_SERVER_PUB".to_owned(), key(1));
    values.insert("AWG_CLIENT_PUB".to_owned(), key(2));
    values
}

fn admission(file: Option<PeerFileContents<'_>>) -> StartupAdmission<'_> {
    StartupAdmission {
        profiles: ProfileAdmission {
            junk: JunkBudget {
                max_packets: 1024,
                max_datagram_bytes: 65_507,
                max_total_bytes: 8 * 1024 * 1024,
            },
            peer_file: file,
        },
        requests: RequestBudget {
            max_socket_buffer_request_bytes: 32 * 1024 * 1024,
            max_fixed_spin_us: 2000,
            max_busy_poll_us: 2000,
        },
    }
}

fn put(values: &mut BTreeMap<String, String>, field: &str, value: &str) {
    values.insert(field.to_owned(), value.to_owned());
}

#[test]
fn unified_defaults_and_summary() {
    let values = values();
    let config = StartupConfig::parse(&ConfigInput::new(&values), admission(None)).unwrap();
    assert_eq!(config.general().mode, Mode::Normal);
    assert_eq!(config.summary().effective_timeout_seconds, 60);
    assert!(!config.summary().stats_enabled);
    assert_eq!(config.profiles().summary().profile_count, 1);
    assert_eq!(config.profiles().summary().junk.payload_bytes, 1500);
    assert_eq!(config.profiles().keys().server.as_bytes(), &[1; 32]);
    assert_eq!(config.recovery().fallback_after_seconds, 20);
    assert_eq!(config.compatibility().not_emulated, [false; 5]);
}

#[test]
fn aggregate_cannot_skip_profile_validation() {
    let mut values = values();
    put(&mut values, "AWG_S4", "257");
    let error = StartupConfig::parse(&ConfigInput::new(&values), admission(None)).unwrap_err();
    assert_eq!(error.field, "AWG_S4");
    put(&mut values, "AWG_S4", "0");
    put(&mut values, "AWG_HEADER_PROTECTION_KEY", &key(3));
    let error = StartupConfig::parse(&ConfigInput::new(&values), admission(None)).unwrap_err();
    assert_eq!(error.field, "AWG_S3");
}

#[test]
fn server_file_requires_matching_supplied_content() {
    let mut values = values();
    put(&mut values, "AWG_MODE", "server");
    put(&mut values, "AWG_CLIENT_PUBS_FILE", "path-marker");
    let error = StartupConfig::parse(&ConfigInput::new(&values), admission(None)).unwrap_err();
    assert_eq!(error.field, "AWG_CLIENT_PUBS_FILE");
    assert_eq!(error.kind, ErrorKind::Missing);
    let supplied = PeerFileContents {
        path: "wrong-path",
        text: "",
    };
    let error =
        StartupConfig::parse(&ConfigInput::new(&values), admission(Some(supplied))).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Invalid);
    assert!(!format!("{error} {error:?}").contains("path-marker"));
}

#[test]
fn server_combines_inline_and_supplied_file_without_duplicate_peers() {
    let mut values = values();
    values.remove("AWG_CLIENT_PUB");
    put(&mut values, "AWG_MODE", "server");
    put(&mut values, "AWG_CLIENT_PUBS_FILE", "peers");
    put(
        &mut values,
        "AWG_CLIENT_PUBS",
        &format!("{},{}", key(2), key(3)),
    );
    let contents = format!("{}\n{}", key(3), key(4));
    let file = PeerFileContents {
        path: "peers",
        text: &contents,
    };
    let config = StartupConfig::parse(&ConfigInput::new(&values), admission(Some(file))).unwrap();
    let peers = &config.profiles().keys().direct_peers;
    assert_eq!(peers.len(), 3);
    for (peer, expected) in peers.iter().zip([2, 3, 4]) {
        assert_eq!(peer.as_bytes(), &[expected; 32]);
    }
}

#[test]
fn combined_peer_limit_is_enforced() {
    let mut values = values();
    put(&mut values, "AWG_MODE", "server");
    put(&mut values, "AWG_CLIENT_PUBS_FILE", "peers");
    let all = (0..=u8::MAX).map(key).collect::<Vec<_>>().join(",");
    put(&mut values, "AWG_CLIENT_PUBS", &all);
    let mut extra = [0; 32];
    extra[0] = 1;
    let contents = STANDARD.encode(extra);
    let file = PeerFileContents {
        path: "peers",
        text: &contents,
    };
    let error =
        StartupConfig::parse(&ConfigInput::new(&values), admission(Some(file))).unwrap_err();
    assert_eq!(error.field, "AWG_CLIENT_PUBS_FILE");
    assert_eq!(error.kind, ErrorKind::OutOfRange);
}

#[test]
fn empty_peer_file_does_not_satisfy_missing_client() {
    let mut values = values();
    values.remove("AWG_CLIENT_PUB");
    put(&mut values, "AWG_MODE", "server");
    put(&mut values, "AWG_CLIENT_PUBS_FILE", "peers");
    let file = PeerFileContents {
        path: "peers",
        text: " , ; ",
    };
    let error =
        StartupConfig::parse(&ConfigInput::new(&values), admission(Some(file))).unwrap_err();
    assert_eq!(error.field, "AWG_CLIENT_PUB");
    assert_eq!(error.kind, ErrorKind::Missing);
}

#[test]
fn unused_file_content_is_not_silently_accepted() {
    let values = values();
    let supplied = PeerFileContents {
        path: "peers",
        text: "",
    };
    let error =
        StartupConfig::parse(&ConfigInput::new(&values), admission(Some(supplied))).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Invalid);
}

#[test]
fn requested_resources_must_fit_explicit_limits() {
    let mut values = values();
    for (field, value) in [
        ("AWG_SOCKET_BUF", "33554433"),
        ("AWG_BUSY_POLL", "2001"),
        ("AWG_SPIN", "2001"),
    ] {
        put(&mut values, field, value);
        let error = StartupConfig::parse(&ConfigInput::new(&values), admission(None)).unwrap_err();
        assert_eq!(error.field, field);
        assert_eq!(error.kind, ErrorKind::OutOfRange);
        values.remove(field);
    }
    let mut limits = admission(None);
    limits.requests.max_socket_buffer_request_bytes = 16 * 1024 * 1024 - 1;
    let error = StartupConfig::parse(&ConfigInput::new(&values), limits).unwrap_err();
    assert_eq!(error.field, "AWG_SOCKET_BUF");
}

#[test]
fn runtime_defaults_and_conflicts_are_explicit() {
    let mut values = values();
    put(&mut values, "AWG_TIMEOUT", "0");
    put(&mut values, "AWG_STATS", "-1");
    put(&mut values, "AWG_RT_TX", "10");
    put(&mut values, "AWG_SPIN", "auto");
    let config = StartupConfig::parse(&ConfigInput::new(&values), admission(None)).unwrap();
    let summary = config.summary();
    assert_eq!(summary.effective_timeout_seconds, 180);
    assert!(!summary.stats_enabled);
    assert!(summary.requested_rt_spin_conflict);
    assert!(summary.adaptive_spin_requested);
    assert_eq!(
        config.performance().scheduling.priority_overrides[2],
        Some(10)
    );
}

#[test]
fn aggregate_debug_redacts_configuration_values() {
    let mut values = values();
    put(&mut values, "AWG_STATE_FILE", "state-marker");
    put(&mut values, "AWG_I1", "<b 0xa1b2c3d4>");
    put(&mut values, "AWG_REKEY_AFTER", "compatibility-marker");
    let config = StartupConfig::parse(&ConfigInput::new(&values), admission(None)).unwrap();
    let debug = format!("{config:?} {:?}", config.profiles());
    for marker in ["state-marker", "a1b2c3d4", "compatibility-marker"] {
        assert!(!debug.contains(marker));
    }
    assert!(!debug.contains(&key(1)));
    assert!(config.compatibility().not_emulated[0]);
}

#[test]
fn diagnostics_are_static_and_report_unresolved_options() {
    use awg_proxy_rust::config::diagnostics::{Diagnostic, collect};

    let mut values = values();
    put(&mut values, "AWG_REKEY_AFTER", "secret-marker");
    put(&mut values, "AWG_REJECT_AFTER", "invalid-marker");
    put(&mut values, "AWG_RT", "10");
    put(&mut values, "AWG_SPIN", "auto");
    let config = StartupConfig::parse(&ConfigInput::new(&values), admission(None)).unwrap();
    let warnings = collect(&config);
    assert_eq!(
        warnings,
        [
            Diagnostic::NotEmulated("AWG_REKEY_AFTER"),
            Diagnostic::RejectAfterNotEnforced,
            Diagnostic::RejectAfterInvalid,
            Diagnostic::RtSpinConflict,
            Diagnostic::AdaptiveSpinUnresolved,
        ]
    );
    for warning in warnings {
        let output = format!("{warning} {warning:?}");
        assert!(!output.contains("secret-marker"));
        assert!(!output.contains("invalid-marker"));
    }
}

#[test]
fn reject_after_warning_is_distinct_from_invalid_input() {
    use awg_proxy_rust::config::diagnostics::{Diagnostic, collect};

    let mut values = values();
    put(&mut values, "AWG_REJECT_AFTER", "149-180");
    let config = StartupConfig::parse(&ConfigInput::new(&values), admission(None)).unwrap();
    assert_eq!(
        collect(&config),
        [
            Diagnostic::RejectAfterNotEnforced,
            Diagnostic::RejectAfterBelowReferenceWarning,
        ]
    );
}

#[test]
fn real_peer_file_snapshot_is_admitted_by_aggregate() {
    use std::fs::{OpenOptions, remove_file};
    use std::io::Write;

    use awg_proxy_rust::config::peer_file::read_peer_file;

    let path = std::env::temp_dir().join(format!("awg-startup-peer-{}", std::process::id()));
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&path)
        .unwrap();
    let mut values = values();
    values.remove("AWG_CLIENT_PUB");
    put(&mut values, "AWG_MODE", "server");
    put(&mut values, "AWG_CLIENT_PUBS_FILE", "peer-label");
    file.write_all(key(3).as_bytes()).unwrap();
    let loaded = read_peer_file("peer-label", &mut file);
    drop(file);
    remove_file(path).unwrap();
    let loaded = loaded.unwrap();
    let config = StartupConfig::parse(
        &ConfigInput::new(&values),
        admission(Some(loaded.contents())),
    )
    .unwrap();
    assert_eq!(config.profiles().keys().direct_peers.len(), 1);
    assert_eq!(
        config.profiles().keys().direct_peers[0].as_bytes(),
        &[3; 32]
    );
}

#[test]
fn rejects_bad_primary_template_without_echoing_value() {
    let mut values = values();
    put(&mut values, "AWG_I3", "<unknown-secret-marker>");
    let error = StartupConfig::parse(&ConfigInput::new(&values), admission(None)).unwrap_err();
    assert_eq!(error.field, "AWG_I3");
    assert_eq!(error.kind, ErrorKind::Invalid);
    assert!(!format!("{error} {error:?}").contains("secret-marker"));
}

#[test]
fn all_twenty_template_fields_are_checked_on_admission() {
    let mut values = values();
    let mut fields = Vec::new();
    for prefix in ["AWG", "AWG_FB", "AWG_FB2", "AWG_FB3"] {
        if prefix != "AWG" {
            for (suffix, value) in [
                ("H1", "1"),
                ("H2", "2"),
                ("H3", "3"),
                ("H4", "4"),
                ("S1", "12"),
                ("S2", "12"),
            ] {
                put(&mut values, &format!("{prefix}_{suffix}"), value);
            }
        }
        for index in 1..=5 {
            let field = format!("{prefix}_I{index}");
            put(&mut values, &field, "<c>");
            fields.push(field);
        }
    }
    assert!(StartupConfig::parse(&ConfigInput::new(&values), admission(None)).is_ok());
    for field in &fields {
        put(&mut values, field, "<r 1501>");
        let error = StartupConfig::parse(&ConfigInput::new(&values), admission(None)).unwrap_err();
        assert_eq!(error.field, field.as_str());
        assert_eq!(error.kind, ErrorKind::OutOfRange);
        put(&mut values, field, "<c>");
    }
}
