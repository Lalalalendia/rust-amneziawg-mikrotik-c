//! Reproducible, bounded, offline sweeps. No file, network or clock inputs.
use awg_proxy_rust::config::cps::{compile_template, validate_template};
use awg_proxy_rust::config::cps_render::{RenderContext, render_into};
use awg_proxy_rust::config::endpoint::{ListenEndpoint, RemoteEndpoint};
use awg_proxy_rust::dns::state::Hints;
use awg_proxy_rust::dns::{Query, Rotation};

/// Every prefix (including empty and full) and every changed single byte.
/// One deletion per position makes 257 * seed.len() + 1 visits in all.
fn sweep(seed: &[u8], mut check: impl FnMut(&[u8])) {
    let mut count = 0;
    for end in 0..=seed.len() {
        check(&seed[..end]);
        count += 1;
    }
    let mut input = seed.to_vec();
    for (pos, original) in seed.iter().copied().enumerate() {
        input.remove(pos);
        check(&input);
        count += 1;
        input.insert(pos, original);
        for byte in 0..=u8::MAX {
            if byte != original {
                input[pos] = byte;
                check(&input);
                count += 1;
            }
        }
        input[pos] = original;
    }
    assert_eq!(count, 257 * seed.len() + 1);
}

#[test]
fn parsed_ranges_always_produce_admissible_queries() {
    let mut accepted = 0;
    let mut rejected = 0;
    for seed in [
        "vpn.example:443,500-512",
        "[2001:db8::1]:65535",
        "127.0.0.1:1",
        ":0",
    ] {
        sweep(seed.as_bytes(), |raw| {
            let text = String::from_utf8_lossy(raw);
            if let Ok(local) = ListenEndpoint::parse(&text) {
                let canonical = std::net::SocketAddr::new(local.address, local.port);
                assert_eq!(ListenEndpoint::parse(&canonical.to_string()), Ok(local));
            }
            let Ok(remote) = RemoteEndpoint::parse(&text) else {
                rejected += 1;
                return;
            };
            accepted += 1;
            assert!((1..=32).contains(&remote.ports.len()));
            for range in &remote.ports {
                assert!(range.low > 0 && range.low <= range.high);
                for port in [range.low, range.high] {
                    assert!(Query::new(&remote, port, None, Rotation::Keep).is_ok());
                }
            }
            assert!(Query::new(&remote, 0, None, Rotation::Next).is_err());
        });
    }
    assert!(accepted > 0 && rejected > 0);
}

#[test]
fn restart_hints_remain_bounded_and_never_grant_new_ports() {
    let remote = RemoteEndpoint::parse("example.test:443,500-512").unwrap();
    let mut accepted = 0;
    let mut denied = 0;
    for seed in [
        "6",
        "4\n443 192.0.2.1\n",
        "6\n512 2001:db8::3\n",
        "4\n22 192.0.2.2\n",
    ] {
        sweep(seed.as_bytes(), |raw| {
            let hint = Hints::parse(raw);
            let Some(addr) = hint.endpoint else {
                assert!(hint.allowed_hint(&remote).is_none());
                assert!(!hint.prefer_ipv6 || raw == b"6");
                return;
            };
            assert!(!addr.ip().is_unspecified() && !addr.ip().is_multicast());
            assert_ne!(addr.port(), 0);
            let family = if hint.prefer_ipv6 { '6' } else { '4' };
            let canonical = format!("{family}\n{} {}\n", addr.port(), addr.ip());
            assert!(Hints::parse(canonical.as_bytes()) == hint);
            if addr.port() == 443 || (500..=512).contains(&addr.port()) {
                accepted += 1;
                assert_eq!(hint.allowed_hint(&remote), Some(addr));
            } else {
                denied += 1;
                assert!(hint.allowed_hint(&remote).is_none());
            }
        });
    }
    assert!(accepted > 0 && denied > 0);
    for length in 67..=256 {
        let value = format!("6\n{:0width$} ::1\n", 443, width = length - 7);
        assert_eq!(value.len(), length);
        assert!(Hints::parse(value.as_bytes()) == Hints::default());
    }
}

#[test]
fn compiled_templates_respect_their_declared_sizes() {
    let context = RenderContext {
        timestamp: 3,
        counter: 1,
    };
    let mut accepted = 0;
    let mut rejected = 0;
    for seed in ["<b 0xaAbB><t><c><dz 3>", "<dz 1500>", "<r 16>", "<dz 1501>"] {
        sweep(seed.as_bytes(), |raw| {
            let text = String::from_utf8_lossy(raw);
            let checked = validate_template("AWG_I1", &text);
            let compiled = compile_template("AWG_I1", &text);
            assert_eq!(
                compiled.as_ref().map(|t| t.shape()).map_err(|e| *e),
                checked
            );
            let Ok(template) = compiled else {
                rejected += 1;
                return;
            };
            accepted += 1;
            let shape = template.shape();
            assert!((1..=32).contains(&shape.segments));
            assert!((1..=1500).contains(&shape.output_bytes));
            assert!(shape.static_bytes <= shape.output_bytes);
            let mut out = [0x6a; 1501];
            let length = render_into(&template, context, &mut out, |bytes| {
                bytes.fill(1);
                Ok::<(), ()>(())
            })
            .unwrap();
            assert_eq!(length, shape.output_bytes);
            assert!(out[length..].iter().all(|byte| *byte == 0x6a));
        });
    }
    assert!(accepted > 0 && rejected > 0);
}
