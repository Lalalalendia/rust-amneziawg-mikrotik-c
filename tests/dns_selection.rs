use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use awg_proxy_rust::config::endpoint::{Host, RemoteEndpoint};
use awg_proxy_rust::dns::{LookupError, Query, Resolver, Rotation};

fn address(value: &str, port: u16) -> Option<SocketAddr> {
    (value != "-").then(|| SocketAddr::new(value.parse().unwrap(), port))
}

#[test]
fn matches_pinned_pick_rec_including_duplicates_and_wraparound() {
    let source = include_str!("fixtures/dns_selection.tsv");
    let endpoint = RemoteEndpoint::parse("records.test:443,51820-51824").unwrap();
    let mut count = 0;
    for line in source.lines().skip(1) {
        let fields: Vec<_> = line.split('\t').collect();
        assert_eq!(fields.len(), 6);
        let current = address(fields[1], 1).map(|a| a.ip());
        let rotation = match fields[2] {
            "0" => Rotation::Keep,
            "1" => Rotation::Next,
            _ => panic!("invalid rotation"),
        };
        let query = Query::new(&endpoint, 51821, current, rotation).unwrap();
        let records = fields[0].split(',').map(|ip| address(ip, 1234).unwrap());
        let selected = query.select(records).unwrap();
        assert_eq!(selected.v4, address(fields[3], 51821), "{line}");
        assert_eq!(selected.v6, address(fields[4], 51821), "{line}");
        assert_eq!(selected.current_present, fields[5] == "1", "{line}");
        count += 1;
    }
    assert_eq!(count, 112);
}

fn query(text: &str, current: Option<IpAddr>) -> Query {
    Query::new(
        &RemoteEndpoint::parse(text).unwrap(),
        443,
        current,
        Rotation::Keep,
    )
    .unwrap()
}

#[test]
fn literals_and_system_localhost_do_not_mix_families() {
    let mut resolver = Resolver::new().unwrap();
    let timeout = Duration::from_secs(3);
    for input in ["127.0.0.1:443", "[::1]:443"] {
        let expected = input.parse::<SocketAddr>().unwrap();
        let selected = resolver
            .resolve(query(input, Some(expected.ip())), timeout)
            .unwrap();
        assert!(selected.current_present);
        assert_eq!(selected.v4.or(selected.v6), Some(expected));
        assert_ne!(selected.v4.is_some(), selected.v6.is_some());
    }
    let ip = "127.0.0.1".parse().unwrap();
    let v6 = resolver
        .resolve(query("[::1]:443", Some(ip)), timeout)
        .unwrap();
    assert!(!v6.current_present);
    let local = resolver
        .resolve(query("localhost:443", Some(ip)), timeout)
        .unwrap();
    assert!(local.current_present);
    assert_eq!(local.v4, address("127.0.0.1", 443));
    assert_eq!(
        resolver
            .resolve(query("localhost:443", None), Duration::ZERO)
            .err(),
        Some(LookupError::Deadline)
    );
}

#[test]
fn rejects_empty_or_excessive_answers_and_unconfigured_ports() {
    let q = query("records.test:443", None);
    assert_eq!(q.select([]).err(), Some(LookupError::Empty));
    let record = "[fe80::1%12]:53".parse().unwrap();
    let selected = q.select([record; 256]).unwrap();
    assert_eq!(selected.v6, Some("[fe80::1%12]:443".parse().unwrap()));
    assert_eq!(
        q.select(std::iter::repeat(record)).err(),
        Some(LookupError::TooManyRecords)
    );
    let mut endpoint = RemoteEndpoint::parse("records.test:443,8443-8444").unwrap();
    for port in [0, 444, 8445] {
        assert_eq!(
            Query::new(&endpoint, port, None, Rotation::Keep).err(),
            Some(LookupError::InvalidEndpoint)
        );
    }
    for invalid in ["", "127.0.0.999", "raw host", "local\0host"] {
        endpoint.host = Host::Dns(invalid.to_owned());
        assert_eq!(
            Query::new(&endpoint, 443, None, Rotation::Keep).err(),
            Some(LookupError::InvalidEndpoint)
        );
    }
}
