use zeroize::{Zeroize, Zeroizing};

use super::super::profile::{Conversion, FrameError, MAX_FRAME, WireProfile, rewrite};
use super::Match;
use crate::config::number::NumberRange;
use crate::crypto::stream::keystream_at;
use crate::protocol::native::{COOKIE_BYTES, INITIATION_BYTES, RESPONSE_BYTES};

fn profile(hp: bool, ranged: bool, trailers: bool, reverse: bool) -> WireProfile {
    let headers = std::array::from_fn(|i| {
        let low = (i as u32 + 1) * 100;
        NumberRange {
            low,
            high: low + if ranged { 31 } else { 0 },
        }
    });
    let (out, incoming) = if reverse { (23, 17) } else { (17, 23) };
    WireProfile {
        headers,
        padding: [16; 4],
        key: hp.then(|| Zeroizing::new([0x33; 32])),
        outgoing: Some(Zeroizing::new([out; 32])),
        incoming: Some(Zeroizing::new([incoming; 32])),
        trailers,
        disable_cookies: false,
        prelude: false,
    }
}

// Same admission and rewrite, but the prior second crypt invocation.
// This isolates the changed decryption operation; the existing C parity
// suite is still needed for independent classification validation.
fn old_decrypt(
    profile: &WireProfile,
    wire: &[u8],
    output: &mut [u8],
) -> Result<Conversion, FrameError> {
    if wire.len() > MAX_FRAME {
        return Err(FrameError::Size);
    }
    let mut stream = profile.key.as_ref().map(|_| Zeroizing::new([0; 16]));
    let Match {
        kind,
        start,
        length,
    } = profile.identify(wire, stream.as_deref_mut())?;
    let body = output.get_mut(..length).ok_or(FrameError::Size)?;
    let (prefix, rest) = wire.split_at(start);
    body.copy_from_slice(&rest[..length]);
    if let Err(error) = profile.crypt(prefix, kind, body) {
        body.zeroize();
        return Err(error);
    }
    rewrite(body, kind, kind.type_word(), profile.incoming.as_ref());
    Ok(Conversion {
        kind,
        length,
        prelude_required: false,
    })
}

fn check(rx: &WireProfile, wire: &[u8], capacity: usize) {
    let mut before = [0x5a; MAX_FRAME];
    let mut after = before;
    let a = old_decrypt(rx, wire, &mut before[..capacity]);
    let b = rx.decode(wire, &mut after[..capacity]);
    assert_eq!(a, b);
    assert_eq!(before, after);
}

#[test]
fn first_word_matches_previous_four_byte_stream() {
    let rx = profile(true, true, false, false);
    for seed in 0u8..=255 {
        let nonce = [seed; 12];
        let mut previous = [0; 4];
        let mut stream = Zeroizing::new([0; 16]);
        keystream_at(rx.key.as_ref().unwrap(), &nonce, 0, &mut previous).unwrap();
        assert_eq!(
            rx.type_mask(&nonce, Some(&mut stream)).unwrap(),
            u32::from_le_bytes(previous)
        );
    }
}

#[test]
fn transport_and_other_shapes_match_previous_decryption() {
    for hp in [false, true] {
        for ranged in [false, true] {
            for trailers in [false, true] {
                for reverse in [false, true] {
                    check_profile(hp, ranged, trailers, reverse);
                }
            }
        }
    }
}

fn check_profile(hp: bool, ranged: bool, trailers: bool, reverse: bool) {
    let tx = profile(hp, ranged, trailers, reverse);
    let rx = profile(hp, ranged, trailers, !reverse);
    let mut wire = [0; MAX_FRAME];
    for (kind, size) in [
        (1u32, INITIATION_BYTES),
        (2, RESPONSE_BYTES),
        (3, COOKIE_BYTES),
        (4, 32),
        (4, 64),
        (4, 92),
        (4, 148),
        (4, 512),
        (4, 1400),
        (4, 1484),
    ] {
        let mut native = vec![0x59; size];
        native[..4].copy_from_slice(&kind.to_le_bytes());
        let encoded = tx.encode(&native, &mut wire, MAX_FRAME).unwrap();
        let data = &wire[..encoded.length];
        check(&rx, data, MAX_FRAME);
        check(&rx, data, size - 1);
        for length in [0, 3, 11, 12, 15, encoded.length - 1] {
            check(&rx, &data[..length], MAX_FRAME);
        }
    }
}

#[test]
fn invalid_lengths_and_short_prefix_keep_error_contract() {
    let mut rx = profile(true, false, false, false);
    for length in 0..48 {
        check(&rx, &[0x59; 48][..length], MAX_FRAME);
    }
    check(&rx, &[0; MAX_FRAME + 1], MAX_FRAME);
    // Construct an internal invalid profile to ensure the optimization
    // does not turn a former short-nonce error into a successful decode.
    rx.padding[3] = 0;
    rx.headers[3] = NumberRange { low: 4, high: 4 };
    let mut native = [0x59; 64];
    native[..4].copy_from_slice(&4u32.to_le_bytes());
    check(&rx, &native, MAX_FRAME);
    assert_eq!(rx.decode(&native, &mut [0; 64]), Err(FrameError::Size));
}
