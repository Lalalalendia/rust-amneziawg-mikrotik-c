use super::{Mode, packet, pair, peer, profiles, read, send, settings};
use awg_proxy_rust::failover::watchdog::{Activity, Decision};
use awg_proxy_rust::runtime::fixed::profiles::ProfileSwitchError;
use awg_proxy_rust::runtime::fixed::{FixedAdapter, ReplaceError, StartError};
use awg_proxy_rust::runtime::lifecycle::StopReason;
use awg_proxy_rust::runtime::supervised::{Supervised, Update};
use awg_proxy_rust::transport::Endpoint;
use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::time::{Duration, Instant};

#[path = "profiles/verified.rs"]
mod verified;

fn chain(stages: usize) -> BTreeMap<String, String> {
    let mut values = settings(0);
    values.remove("AWG_HEADER_PROTECTION_KEY");
    values.insert("AWG_RANDOM_TRAILERS".into(), "0".into());
    for i in 1..=4 {
        values.insert(format!("AWG_H{i}"), (100 + i).to_string());
        values.insert(format!("AWG_S{i}"), "0".into());
    }
    for (stage, prefix) in ["AWG_FB", "AWG_FB2", "AWG_FB3"]
        .into_iter()
        .take(stages)
        .enumerate()
    {
        for i in 1..=4 {
            values.insert(
                format!("{prefix}_H{i}"),
                ((stage + 2) * 100 + i).to_string(),
            );
            values.insert(format!("{prefix}_S{i}"), "0".into());
        }
    }
    values
}

fn verify_stage(
    adapter: &mut FixedAdapter,
    client: &std::net::UdpSocket,
    remote: &std::net::UdpSocket,
    stage: usize,
) {
    let (front, back) = adapter.addresses().unwrap();
    let data = packet(4, 96, 17);
    client.send_to(&data, front).unwrap();
    send(adapter, true);
    let wire = read(remote, back);
    let header = ((stage + 1) * 100 + 4) as u32;
    assert_eq!(wire[..4], header.to_le_bytes());
    remote.send_to(&wire, back).unwrap();
    send(adapter, false);
    assert_eq!(read(client, front), data);
}

#[test]
fn all_four_profiles_round_trip_and_return_to_primary() {
    let (client, local) = peer();
    let (remote, endpoint) = peer();
    let values = chain(3);
    let set = profiles(&values, Mode::Normal);
    let mut owner = FixedAdapter::bind_fallback(pair(local, endpoint), &set).unwrap();
    let front = owner.addresses().unwrap().0;
    verify_stage(&mut owner, &client, &remote, 0);
    for stage in [1, 2, 3, 0] {
        let epoch = owner.remote_epoch().unwrap();
        owner.switch_profile(&epoch, stage, endpoint).unwrap();
        assert_eq!(owner.active_profile(), Some(stage));
        assert_eq!(owner.addresses().unwrap().0, front);
        assert_eq!(
            owner.switch_profile(&epoch, 0, endpoint),
            Err(ProfileSwitchError::Replace(ReplaceError::Stale))
        );
        assert_eq!(owner.sockets().usage().current(), 2);
        verify_stage(&mut owner, &client, &remote, stage);
    }
    assert_eq!(owner.sockets().usage().peak(), 3);
    owner.stop(StopReason::Requested).unwrap();
    assert_eq!(owner.active_profile(), None);
    assert_eq!(owner.sockets().usage().current(), 0);
}

#[test]
fn failed_bind_restores_candidate_and_preserves_old_codec_and_route() {
    let (client, local) = peer();
    let (old, first) = peer();
    let (new, second) = peer();
    let values = chain(1);
    let set = profiles(&values, Mode::Normal);
    let mut owner = FixedAdapter::bind_fallback(pair(local, first), &set).unwrap();
    let epoch = owner.remote_epoch().unwrap();
    let original = owner.addresses().unwrap();
    let busy = Endpoint {
        bind: second.peer,
        ..second
    };
    assert_eq!(
        owner.switch_profile(&epoch, 1, busy),
        Err(ProfileSwitchError::Replace(ReplaceError::Transport(
            ErrorKind::AddrInUse
        )))
    );
    assert_eq!(owner.active_profile(), Some(0));
    assert_eq!(owner.addresses().unwrap(), original);
    assert_eq!(owner.sockets().usage().current(), 2);
    verify_stage(&mut owner, &client, &old, 0);
    owner.switch_profile(&epoch, 1, second).unwrap();
    verify_stage(&mut owner, &client, &new, 1);
}

#[test]
fn unavailable_and_current_stages_fail_before_opening_socket() {
    let (_client, local) = peer();
    let (_remote, endpoint) = peer();
    let values = chain(1);
    let set = profiles(&values, Mode::Normal);
    let mut owner = FixedAdapter::bind_fallback(pair(local, endpoint), &set).unwrap();
    let epoch = owner.remote_epoch().unwrap();
    for stage in [0, 2, 3, 4, usize::MAX] {
        assert_eq!(
            owner.switch_profile(&epoch, stage, endpoint),
            Err(ProfileSwitchError::UnsupportedStage)
        );
    }
    assert_eq!(owner.sockets().usage().peak(), 2);
    owner.stop(StopReason::Requested).unwrap();
    assert_eq!(
        owner.switch_profile(&epoch, 1, endpoint),
        Err(ProfileSwitchError::Replace(ReplaceError::Stopped))
    );
}

#[test]
fn explicit_constructor_does_not_change_old_admission_contract() {
    let (_client, local) = peer();
    let (_remote, endpoint) = peer();
    let values = chain(1);
    let set = profiles(&values, Mode::Normal);
    assert_eq!(
        FixedAdapter::bind(pair(local, endpoint), &set, Mode::Normal).err(),
        Some(StartError::UnsupportedProfile)
    );
    assert_eq!(
        FixedAdapter::bind_fallback(pair(local, endpoint), &profiles(&chain(0), Mode::Normal))
            .err(),
        Some(StartError::UnsupportedProfile)
    );
}

fn active_sample() -> Activity {
    Activity {
        client_sent: true,
        ..Activity::default()
    }
}

#[test]
fn pending_profile_is_not_committed_and_reply_cancels_it() {
    let (_client, local) = peer();
    let (_remote, first) = peer();
    let (_backup, second) = peer();
    let owner = FixedAdapter::bind_fallback(
        pair(local, first),
        &profiles(&chain(2), Mode::Normal),
    )
    .unwrap();
    let start = Instant::now();
    let mut service = Supervised::new_fallback(owner, 60, 10, false, start).unwrap();
    let epoch = service.adapter().remote_epoch().unwrap();
    let addresses = service.adapter().addresses().unwrap();
    let mut now = start + Duration::from_secs(5);
    assert_eq!(
        service.observe(&epoch, now, active_sample(), |_| panic!("early switch")),
        Ok(Update::Hold)
    );
    now += Duration::from_secs(5);
    assert_eq!(
        service.observe(&epoch, now, active_sample(), |_| None),
        Ok(Update::AwaitingCandidate(Decision::SwitchProfile(1)))
    );
    assert_eq!(service.adapter().active_profile(), Some(0));
    assert_eq!(service.adapter().addresses().unwrap(), addresses);
    now += Duration::from_secs(5);
    let replied = Activity {
        remote_replied: true,
        ..Activity::default()
    };
    assert_eq!(
        service.observe(&epoch, now, replied, |_| panic!("cancelled switch")),
        Ok(Update::Hold)
    );
    now += Duration::from_secs(5);
    assert_eq!(
        service.observe(&epoch, now, active_sample(), |_| panic!("early switch")),
        Ok(Update::Hold)
    );
    now += Duration::from_secs(5);
    assert!(matches!(
        service.observe(&epoch, now, active_sample(), |decision| {
            assert_eq!(decision, Decision::SwitchProfile(1));
            Some(second)
        }),
        Ok(Update::Replaced(Decision::SwitchProfile(1), _))
    ));
    assert_eq!(service.adapter().active_profile(), Some(1));
    assert_eq!(service.adapter().addresses().unwrap().0, addresses.0);
    assert_eq!(
        service.observe(&epoch, now, replied, |_| None),
        Err(ReplaceError::Stale)
    );
}

#[test]
fn failed_bind_retries_same_stage_then_cycles_without_skipping() {
    let (_client, local) = peer();
    let (_remote, first) = peer();
    let (_backup, second) = peer();
    let owner = FixedAdapter::bind_fallback(
        pair(local, first),
        &profiles(&chain(2), Mode::Normal),
    )
    .unwrap();
    let start = Instant::now();
    let mut service = Supervised::new_fallback(owner, 60, 5, false, start).unwrap();
    let original = service.adapter().addresses().unwrap();
    let epoch = service.adapter().remote_epoch().unwrap();
    let busy = Endpoint {
        bind: second.peer,
        ..second
    };
    let mut now = start + Duration::from_secs(5);
    assert_eq!(
        service.observe(&epoch, now, active_sample(), |decision| {
            assert_eq!(decision, Decision::SwitchProfile(1));
            Some(busy)
        }),
        Err(ReplaceError::Transport(ErrorKind::AddrInUse))
    );
    assert_eq!(service.adapter().active_profile(), Some(0));
    assert_eq!(service.adapter().addresses().unwrap(), original);
    assert_eq!(service.adapter().sockets().usage().current(), 2);

    for stage in [1, 2, 0] {
        let epoch = service.adapter().remote_epoch().unwrap();
        now += Duration::from_secs(5);
        assert!(matches!(
            service.observe(&epoch, now, active_sample(), |decision| {
                assert_eq!(decision, Decision::SwitchProfile(stage));
                Some(second)
            }),
            Ok(Update::Replaced(Decision::SwitchProfile(value), _)) if value == stage
        ));
        assert_eq!(service.adapter().active_profile(), Some(usize::from(stage)));
        assert_eq!(service.adapter().addresses().unwrap().0, original.0);
        assert_eq!(service.adapter().sockets().usage().current(), 2);
    }
    assert_eq!(service.adapter().sockets().usage().peak(), 3);
    service.stop(StopReason::Requested).unwrap();
    assert_eq!(service.adapter().sockets().usage().current(), 0);
}

#[test]
fn supervisor_requires_explicit_fallback_and_starts_at_actual_stage() {
    let (_client, local) = peer();
    let (_remote, first) = peer();
    let start = Instant::now();
    let values = chain(2);
    let set = profiles(&values, Mode::Normal);
    let owner = FixedAdapter::bind_fallback(pair(local, first), &set).unwrap();
    assert!(Supervised::new(owner, 60, false, start).is_none());
    let mut owner = FixedAdapter::bind_fallback(pair(local, first), &set).unwrap();
    let epoch = owner.remote_epoch().unwrap();
    owner.switch_profile(&epoch, 1, first).unwrap();
    let mut service = Supervised::new_fallback(owner, 60, 5, false, start).unwrap();
    let epoch = service.adapter().remote_epoch().unwrap();
    assert_eq!(
        service.observe(
            &epoch,
            start + Duration::from_secs(5),
            active_sample(),
            |_| None,
        ),
        Ok(Update::AwaitingCandidate(Decision::SwitchProfile(2)))
    );
    assert_eq!(service.adapter().active_profile(), Some(1));
}
