use awg_proxy_rust::config::endpoint::{PortRange, RemoteEndpoint};
use awg_proxy_rust::config::general::Mode;
use awg_proxy_rust::config::number::NumberRange;
use awg_proxy_rust::config::recovery::{RecoveryConfig, SoftRotation};
use awg_proxy_rust::failover::pick_port;
use awg_proxy_rust::failover::rotation::{Schedule, Status, Traffic};
use awg_proxy_rust::failover::watchdog::{Activity, Decision, DnsChange, Watchdog};

fn config(time: Option<(u32, u32)>, volume: Option<(u32, u32)>) -> RecoveryConfig {
    let span = |(low, high)| NumberRange { low, high };
    RecoveryConfig {
        rotation_seconds: time.map(span),
        rotation_mebibytes: volume.map(span),
        soft_rotation: SoftRotation::Auto,
        fallback_after_seconds: 20,
    }
}

#[test]
fn keepalives_and_idle_time_alone_never_reconnect() {
    let mut watch = Watchdog::new(Mode::Normal, 1, 60, 20, false).unwrap();
    for i in 0..100_000 {
        assert_eq!(
            watch.tick(Activity {
                client_sent: i % 5 == 0,
                ..Activity::default()
            }),
            Decision::Hold
        );
    }
    let init = Activity {
        initiation: true,
        ..Activity::default()
    };
    assert_eq!(watch.tick(init), Decision::Reconnect);
    assert_eq!(watch.tick(init), Decision::Hold);
    assert_eq!(
        watch.tick(Activity {
            remote_replied: true,
            ..init
        }),
        Decision::Hold
    );
    for _ in 0..15 {
        assert_eq!(watch.tick(Activity::default()), Decision::Hold);
    }
    watch.stop();
    assert_eq!(watch.tick(init), Decision::Stopped);
}

#[test]
fn a_reply_resets_profile_failures_and_silence_only_advances_active_samples() {
    let mut watch = Watchdog::new(Mode::Normal, 3, 10, 10, false).unwrap();
    let active = Activity {
        client_sent: true,
        ..Activity::default()
    };
    let init = Activity {
        initiation: true,
        ..active
    };
    let answer = Activity {
        remote_replied: true,
        ..active
    };
    assert_eq!(watch.tick(init), Decision::Hold);
    assert_eq!(watch.tick(answer), Decision::Hold);
    for stage in [1, 2, 0] {
        assert_eq!(watch.tick(active), Decision::Hold);
        assert_eq!(watch.tick(Activity::default()), Decision::Hold);
        assert_eq!(watch.tick(init), Decision::SwitchProfile(stage));
        assert_eq!(watch.current_profile(), stage);
    }
    for mode in [Mode::Reverse, Mode::Server] {
        let mut other = Watchdog::new(mode, 3, 10, 5, false).unwrap();
        assert_eq!(other.tick(init), Decision::Hold);
        assert_eq!(other.tick(Activity::default()), Decision::Reconnect);
    }
    assert!(Watchdog::new(Mode::Normal, 5, 10, 10, false).is_none());
}

#[test]
fn port_retries_and_family_reset_have_separate_cadences() {
    let mut watch = Watchdog::new(Mode::Normal, 1, 60, 20, true).unwrap();
    for i in 1..=8 {
        assert_eq!(
            watch.tick(Activity {
                initiation: true,
                ..Activity::default()
            }),
            Decision::Hold
        );
        assert_eq!(watch.tick(Activity::default()), Decision::Hold);
        assert_eq!(
            watch.tick(Activity::default()),
            Decision::RetryPort {
                reset_family: i % 4 == 0
            }
        );
    }
}

#[test]
fn dns_errors_are_not_negative_answers() {
    let mut change = DnsChange::default();
    for present in [Some(false), None, Some(true), Some(false), None] {
        assert!(!change.refresh(present));
    }
    assert!(change.refresh(Some(false)));
    assert!(!change.refresh(Some(false)));
}

#[test]
fn ordered_port_ranges_preserve_weights_and_redraw_at_most_once() {
    let remote = RemoteEndpoint::parse("records.test:443,8000-8002,443").unwrap();
    for (n, expected) in [443, 8000, 8001, 8002, 443].into_iter().enumerate() {
        assert_eq!(
            pick_port(&remote.ports, 0, || u64::try_from(n).unwrap()),
            Some(expected)
        );
    }
    let mut draws = 0;
    assert_eq!(
        pick_port(&remote.ports, 443, || {
            draws += 1;
            0
        }),
        Some(443)
    );
    assert_eq!(draws, 2);
    assert_eq!(
        pick_port(&remote.ports[..1], 443, || {
            draws += 1;
            0
        }),
        Some(443)
    );
    assert_eq!(draws, 3);
    assert_eq!(pick_port(&[], 0, || panic!()), None);
    assert_eq!(
        pick_port(&[PortRange { low: 3, high: 1 }], 0, || panic!()),
        None
    );
}

#[test]
fn timer_wrap_and_backoff_preserve_the_reached_threshold() {
    let policy = config(Some((10, 10)), None);
    let mut schedule = Schedule::new(&policy, u32::MAX - 1, || 42).unwrap();
    assert_eq!(schedule.update(u32::MAX, u64::MAX, true), Status::Waiting);
    assert_eq!(schedule.update(0, 0, true), Status::Due);
    assert_eq!(schedule.update(1, 0, true), Status::Due);
    assert_eq!(schedule.update(2, 0, true), Status::Forced);
    schedule.failed(2);
    assert_eq!(schedule.update(3, 0, true), Status::Waiting);
    assert_eq!(schedule.update(4, 0, true), Status::Due);
}

#[test]
fn quiet_windows_require_an_answerable_packet() {
    let schedule = Schedule::new(&config(None, Some((1, 1))), 0, || 42).unwrap();
    assert!(!schedule.window(100, 94, 99, Traffic::User));
    assert!(schedule.window(100, 93, 0, Traffic::User));
    assert!(schedule.window(100, 93, 94, Traffic::Initiation));
    assert!(!schedule.window(100, 93, 93, Traffic::Initiation));
    assert!(!schedule.window(100, 93, 99, Traffic::Keepalive));
    assert!(schedule.window(3, u32::MAX - 3, 1, Traffic::User));
}

#[test]
fn volume_and_timer_use_the_first_threshold_without_integer_wrap() {
    let policy = config(Some((1800, 7200)), Some((1, 1)));
    let mut schedule = Schedule::new(&policy, 0, || 0).unwrap();
    assert_eq!(schedule.update(1, (1 << 20) - 1, false), Status::Waiting);
    assert_eq!(schedule.update(2, 1, false), Status::Due);
    schedule.failed(2);
    assert_eq!(schedule.update(61, u64::MAX, true), Status::Waiting);
    assert_eq!(schedule.update(62, 0, true), Status::Due);
    let mut timer = Schedule::new(&policy, 0, || 0).unwrap();
    assert_eq!(timer.update(359, 0, false), Status::Waiting);
    assert_eq!(timer.update(360, 0, false), Status::Due);
    let widest = config(None, Some((1, u32::MAX)));
    let mut max = Schedule::new(&widest, 0, || u64::from(u32::MAX) - 1).unwrap();
    assert_eq!(
        max.update(0, (u64::from(u32::MAX) << 20) - 1, false),
        Status::Waiting
    );
    assert_eq!(max.update(1, 1, false), Status::Due);
    let mut disabled = Schedule::new(&config(None, None), 0, || panic!()).unwrap();
    assert_eq!(disabled.update(u32::MAX, u64::MAX, true), Status::Waiting);
}
