use std::collections::BTreeMap;

use awg_proxy_rust::config::general::Mode;
use awg_proxy_rust::config::input::ConfigInput;
use awg_proxy_rust::config::performance::{
    AutomaticValue, DEFAULT_BUFFER_BYTES, HardwareFacts, PerformanceConfig, Sender,
};

fn parse(items: &[(&str, &str)]) -> PerformanceConfig {
    let values = snapshot(items);
    PerformanceConfig::parse(&ConfigInput::new(&values)).unwrap()
}

fn snapshot(items: &[(&str, &str)]) -> BTreeMap<String, String> {
    items
        .iter()
        .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
        .collect()
}

const STRONG: HardwareFacts = HardwareFacts {
    wide: true,
    available_cpus: 4,
};

const WEAK: HardwareFacts = HardwareFacts {
    wide: false,
    available_cpus: 4,
};

#[test]
fn raw_defaults() {
    let config = parse(&[]);
    let sched = config.scheduling;
    assert_eq!(sched.client_to_server_core, None);
    assert_eq!(sched.server_to_client_core, None);
    assert!(sched.auto_cpu);
    assert_eq!(sched.sender_c2s, Sender::Auto);
    assert_eq!(sched.sender_s2c, Sender::Auto);
    assert_eq!(sched.priority, 0);
    assert_eq!(sched.priority_overrides, [None; 3]);
    assert_eq!(sched.rps_mask, None);
    assert!(!sched.manually_selected);
    assert_eq!(config.io.socket_buffer, AutomaticValue::Auto);
    assert_eq!(config.io.batch_wait, AutomaticValue::Auto);
    assert_eq!(config.io.spin, AutomaticValue::Fixed(0));
    assert_eq!(config.io.busy_poll_us, 0);
    assert_eq!(config.io.tx_min, 8);
    assert_eq!(config.io.tx_slots, 4);
    assert!(!config.io.no_gro);
    assert!(!config.io.no_gso);
    assert!(!config.io.no_df);
}

#[test]
fn requested_cpu_and_sender_modes() {
    let config = parse(&[
        ("AWG_CPU_C2S", "2"),
        ("AWG_CPU_S2C", "-1"),
        ("AWG_AUTO_CPU", "off"),
        ("AWG_TX_C2S", "3"),
        ("AWG_TX_S2C", "off"),
        ("AWG_RPS", "0000000a"),
    ]);
    let sched = config.scheduling;
    assert_eq!(sched.client_to_server_core, Some(2));
    assert_eq!(sched.server_to_client_core, None);
    assert!(!sched.auto_cpu);
    assert_eq!(sched.sender_c2s, Sender::Core(3));
    assert_eq!(sched.sender_s2c, Sender::Disabled);
    assert_eq!(sched.rps_mask, Some(10));
    assert!(sched.manually_selected);
}

#[test]
fn sender_auto_absent_is_not_explicit_enable() {
    assert_eq!(
        parse(&[("AWG_TX_C2S", "auto")]).scheduling.sender_c2s,
        Sender::Enabled
    );
    assert_eq!(
        parse(&[("AWG_TX_S2C", "on")]).scheduling.sender_s2c,
        Sender::Enabled
    );
    assert_eq!(
        parse(&[("AWG_TX_C2S", "0")]).scheduling.sender_c2s,
        Sender::Core(0)
    );
}

#[test]
fn manual_selection_preserves_explicit_zero() {
    for (field, value) in [
        ("AWG_RT", "0"),
        ("AWG_CPU_C2S", "-1"),
        ("AWG_RPS", "0"),
        ("AWG_TX_C2S", "0"),
    ] {
        assert!(parse(&[(field, value)]).scheduling.manually_selected);
    }
    assert!(!parse(&[("AWG_TX_C2S", "on")]).scheduling.manually_selected);
}

#[test]
fn priority_clamps_and_inheritance() {
    let config = parse(&[
        ("AWG_RT", "80"),
        ("AWG_RT_C2S", "-2"),
        ("AWG_RT_S2C", "60"),
        ("AWG_RT_TX", ""),
    ]);
    assert_eq!(config.scheduling.priority, 50);
    assert_eq!(
        config.scheduling.priority_overrides,
        [Some(0), Some(50), None]
    );
}

#[test]
fn io_settings_and_normalized_bounds() {
    let config = parse(&[
        ("AWG_SOCKET_BUF", "4096"),
        ("AWG_BATCH_WAIT", "3000"),
        ("AWG_SPIN", "auto"),
        ("AWG_BUSY_POLL", "12"),
        ("AWG_TX_MIN", "16"),
        ("AWG_TX_SLOTS", "99"),
        ("AWG_NO_GRO", "1"),
        ("AWG_NO_GSO", "-1"),
        ("AWG_NO_DF", "2"),
    ]);
    assert_eq!(config.io.socket_buffer, AutomaticValue::Fixed(4096));
    assert_eq!(config.io.batch_wait, AutomaticValue::Fixed(2000));
    assert_eq!(config.io.spin, AutomaticValue::Auto);
    assert_eq!(config.io.busy_poll_us, 12);
    assert_eq!(config.io.tx_min, 16);
    assert_eq!(config.io.tx_slots, 8);
    assert!(config.io.no_gro && config.io.no_gso && config.io.no_df);
    let bounded = parse(&[("AWG_TX_SLOTS", "-3"), ("AWG_BATCH_WAIT", "-3")]);
    assert_eq!(bounded.io.tx_slots, 2);
    assert_eq!(bounded.io.batch_wait, AutomaticValue::Fixed(0));
}

#[test]
fn hardware_facts_are_injected() {
    let config = parse(&[]);
    let strong = config.io_defaults(STRONG, Mode::Normal);
    let weak = config.io_defaults(WEAK, Mode::Normal);
    assert_eq!(strong.receive_buffer_ceiling, DEFAULT_BUFFER_BYTES);
    assert_eq!(weak.receive_buffer_ceiling, DEFAULT_BUFFER_BYTES);
    assert!(!strong.receive_buffer_adaptive);
    assert!(weak.receive_buffer_adaptive);
    assert_eq!(strong.batch_wait_us, 300);
    assert_eq!(weak.batch_wait_us, 0);
    assert!(
        !HardwareFacts {
            wide: true,
            available_cpus: 3
        }
        .strong()
    );
}

#[test]
fn automatic_batch_wait_requires_normal_mode_without_spin() {
    for mode in [Mode::Reverse, Mode::Server] {
        assert_eq!(parse(&[]).io_defaults(STRONG, mode).batch_wait_us, 0);
    }
    for (field, value) in [
        ("AWG_AUTO_CPU", "off"),
        ("AWG_SPIN", "auto"),
        ("AWG_SPIN", "2"),
    ] {
        let config = parse(&[(field, value)]);
        assert_eq!(config.io_defaults(STRONG, Mode::Normal).batch_wait_us, 0);
    }
}

#[test]
fn explicit_io_overrides_hardware_defaults() {
    let config = parse(&[("AWG_SOCKET_BUF", "8192"), ("AWG_BATCH_WAIT", "50")]);
    let effective = config.io_defaults(WEAK, Mode::Server);
    assert_eq!(effective.receive_buffer_ceiling, 8192);
    assert!(!effective.receive_buffer_adaptive);
    assert_eq!(effective.batch_wait_us, 50);
}

#[test]
fn malformed_settings_are_rejected_without_value_in_error() {
    for (field, value) in [
        ("AWG_CPU_C2S", "-2"),
        ("AWG_TX_C2S", "2147483648"),
        ("AWG_RPS", "123456789"),
        ("AWG_SOCKET_BUF", "0"),
        ("AWG_SOCKET_BUF", "-1"),
        ("AWG_SPIN", "-1"),
        ("AWG_BUSY_POLL", "-1"),
        ("AWG_TX_MIN", "-1"),
        ("AWG_BATCH_WAIT", "auto"),
        ("AWG_NO_GRO", "true"),
        ("AWG_RT", "secret-marker"),
        ("AWG_AUTO_CPU", "secret-marker"),
        ("AWG_TX_S2C", "secret-marker"),
    ] {
        let values = snapshot(&[(field, value)]);
        let error = PerformanceConfig::parse(&ConfigInput::new(&values)).unwrap_err();
        assert_eq!(error.field, field);
        assert!(!format!("{error} {error:?}").contains("secret-marker"));
    }
}
