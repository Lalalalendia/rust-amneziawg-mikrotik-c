use std::collections::BTreeMap;

use awg_proxy_rust::config::error::ConfigError;
use awg_proxy_rust::config::input::ConfigInput;
use awg_proxy_rust::config::number::NumberRange;
use awg_proxy_rust::config::performance::HardwareFacts;
use awg_proxy_rust::config::recovery::{RecoveryConfig, SoftRotation};

fn parse(items: &[(&str, &str)]) -> Result<RecoveryConfig, ConfigError> {
    let values: BTreeMap<_, _> = items
        .iter()
        .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
        .collect();
    RecoveryConfig::parse(&ConfigInput::new(&values))
}

#[test]
fn defaults() {
    let config = parse(&[]).unwrap();
    assert_eq!(
        config.rotation_seconds,
        Some(NumberRange {
            low: 1800,
            high: 7200
        })
    );
    assert_eq!(config.rotation_mebibytes, None);
    assert_eq!(config.soft_rotation, SoftRotation::Auto);
    assert_eq!(config.fallback_after_seconds, 20);
}

#[test]
fn units_ranges_and_fallback_clamp() {
    let config = parse(&[
        ("AWG_PORT_ROTATE", "5m-1h"),
        ("AWG_PORT_ROTATE_MB", "100M-2GB"),
        ("AWG_FB_AFTER", "1"),
    ])
    .unwrap();
    assert_eq!(
        config.rotation_seconds,
        Some(NumberRange {
            low: 300,
            high: 3600
        })
    );
    assert_eq!(
        config.rotation_mebibytes,
        Some(NumberRange {
            low: 100,
            high: 2048
        })
    );
    assert_eq!(config.fallback_after_seconds, 5);
}

#[test]
fn singleton_and_explicit_disable() {
    let config = parse(&[
        ("AWG_PORT_ROTATE", "1800s"),
        ("AWG_PORT_ROTATE_MB", "1g"),
    ])
    .unwrap();
    assert_eq!(
        config.rotation_seconds,
        Some(NumberRange {
            low: 1800,
            high: 1800
        })
    );
    assert_eq!(
        config.rotation_mebibytes,
        Some(NumberRange {
            low: 1024,
            high: 1024
        })
    );
    for off in ["0", "off"] {
        let config = parse(&[("AWG_PORT_ROTATE", off), ("AWG_PORT_ROTATE_MB", off)]).unwrap();
        assert_eq!(config.rotation_seconds, None);
        assert_eq!(config.rotation_mebibytes, None);
    }
}

#[test]
fn automatic_and_explicit_soft_rotation() {
    let strong = HardwareFacts {
        wide: true,
        available_cpus: 4,
    };
    let weak = HardwareFacts {
        wide: true,
        available_cpus: 2,
    };
    let auto = parse(&[]).unwrap();
    assert!(auto.soft_rotation_default(strong));
    assert!(!auto.soft_rotation_default(weak));
    let enabled = parse(&[("AWG_PORT_ROTATE_SOFT", "on")]).unwrap();
    assert!(enabled.soft_rotation_default(weak));
    let disabled = parse(&[("AWG_PORT_ROTATE_SOFT", "off")]).unwrap();
    assert!(!disabled.soft_rotation_default(strong));
}

#[test]
fn malformed_and_overflowing_spans_fail_closed() {
    for value in [
        "1H",
        "2h-1h",
        "1-0",
        "0s",
        "1.5h",
        "1m-",
        "1m-2m-3m",
        "4294967295h",
        "4294967296",
        " 1h",
        "1h ",
        "secret-marker",
    ] {
        let error = parse(&[("AWG_PORT_ROTATE", value)]).unwrap_err();
        assert_eq!(error.field, "AWG_PORT_ROTATE");
        assert!(!format!("{error} {error:?}").contains("secret-marker"));
    }
    for value in ["1h", "0MB", "4294967295G", "2G-1G", "1KB"] {
        assert!(parse(&[("AWG_PORT_ROTATE_MB", value)]).is_err());
    }
}
