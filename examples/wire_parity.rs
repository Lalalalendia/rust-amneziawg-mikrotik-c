//! Offline cross-language harness. All inputs are synthetic.
use std::collections::BTreeMap;
use std::io::{self, Read, Write};

use awg_proxy_rust::config::general::Mode;
use awg_proxy_rust::config::input::ConfigInput;
use awg_proxy_rust::config::profile_set::{ProfileAdmission, ProfileSet};
use awg_proxy_rust::config::validation::JunkBudget;
use awg_proxy_rust::protocol::native::MessageKind;
use awg_proxy_rust::protocol::wire::WireProfile;
use base64::{Engine as _, engine::general_purpose::STANDARD};

const PADS: [[usize; 4]; 7] = [
    [0, 0, 0, 0],
    [7, 9, 0, 0],
    [9, 20, 7, 5],
    [12, 13, 16, 19],
    [16, 16, 16, 16],
    [14, 14, 14, 14],
    [1352, 1408, 1436, 256],
];

fn profile(id: usize, mode: Mode, disable: bool) -> WireProfile {
    let mut values = BTreeMap::new();
    values.insert("AWG_SERVER_PUB".into(), STANDARD.encode([0x11; 32]));
    values.insert("AWG_CLIENT_PUB".into(), STANDARD.encode([0x22; 32]));
    values.insert("AWG_JC".into(), usize::from(id != 0).to_string());
    values.insert("AWG_JMIN".into(), "2".into());
    values.insert("AWG_JMAX".into(), "8".into());
    for (offset, pad) in PADS[id].iter().enumerate() {
        let index = offset + 1;
        values.insert(format!("AWG_S{index}"), pad.to_string());
        let low = if id == 0 { index } else { index * 100 };
        let high = if id >= 2 { low + 31 } else { low };
        values.insert(format!("AWG_H{index}"), format!("{low}-{high}"));
    }
    if matches!(id, 3 | 4 | 6) {
        values.insert("AWG_HEADER_PROTECTION_KEY".into(), "33".repeat(32));
    }
    if matches!(id, 4 | 5) {
        values.insert("AWG_RANDOM_TRAILERS".into(), "1".into());
    }
    if disable {
        values.insert("AWG_DISABLE_COOKIES".into(), "1".into());
    }
    let input = ConfigInput::new(&values);
    let profiles = ProfileSet::parse(
        &input,
        mode,
        ProfileAdmission {
            junk: JunkBudget {
                max_packets: 2,
                max_datagram_bytes: 16,
                max_total_bytes: 256,
            },
            peer_file: None,
        },
    )
    .unwrap();
    WireProfile::new(&profiles, mode, 0).unwrap()
}

fn read_frame(reader: &mut impl Read) -> Vec<u8> {
    let mut size = [0; 2];
    reader.read_exact(&mut size).unwrap();
    let n = usize::from(u16::from_le_bytes(size));
    assert!((1..=1500).contains(&n));
    let mut bytes = vec![0; n];
    reader.read_exact(&mut bytes).unwrap();
    bytes
}

fn main() {
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    for id in 0..PADS.len() {
        for (send, recv) in [(Mode::Normal, Mode::Reverse), (Mode::Reverse, Mode::Normal)] {
            let tx = profile(id, send, false);
            let rx = profile(id, recv, false);
            for _ in 0..8 {
                let native = read_frame(&mut input);
                let wire = read_frame(&mut input);
                let mut decoded = [0; 1500];
                let info = rx.decode(&wire, &mut decoded).unwrap();
                assert_eq!(&decoded[..info.length], native.as_slice());
                let mut encoded = [0; 1500];
                let packet = tx.encode(&native, &mut encoded, 500).unwrap();
                assert_eq!(packet.kind, info.kind);
                assert_eq!(
                    packet.prelude_required,
                    info.kind == MessageKind::Initiation && id != 0
                );
                let n = u16::try_from(packet.length).unwrap();
                output.write_all(&n.to_le_bytes()).unwrap();
                output.write_all(&encoded[..packet.length]).unwrap();
            }
        }
    }
    assert_eq!(input.read(&mut [0]).unwrap(), 0);
    output.flush().unwrap();
}

#[cfg(test)]
mod tests {
    use super::{Mode, PADS, profile};
    use awg_proxy_rust::protocol::wire::FrameError;

    #[test]
    fn short_buffers_and_malformed_messages_leave_the_output_unchanged() {
        let p = profile(3, Mode::Normal, true);
        let mut output = [0xab; 1500];
        let mut message = [0; 148];
        message[0] = 1;
        for n in 0..148 {
            assert_eq!(
                p.encode(&message[..n], &mut output, 500),
                Err(FrameError::InvalidNative)
            );
        }
        for n in 0..160 {
            assert_eq!(
                p.encode(&message, &mut output[..n], 500),
                Err(FrameError::Size)
            );
        }
        message[0] = 3;
        assert_eq!(
            p.encode(&message[..64], &mut output, 500),
            Err(FrameError::CookiesDisabled)
        );
        assert_eq!(p.decode(&[0; 1501], &mut output), Err(FrameError::Size));
        for n in 0..44 {
            assert_eq!(
                p.decode(&message[..n], &mut output),
                Err(FrameError::UnknownFrame)
            );
        }
        assert_eq!(output, [0xab; 1500]);
    }

    #[test]
    fn exact_mtu_and_guard_bytes_for_all_profiles() {
        for (id, padding) in PADS.iter().enumerate() {
            let tx = profile(id, Mode::Normal, false);
            let rx = profile(id, Mode::Reverse, false);
            let mut native = [0x55; 1501];
            native[..4].copy_from_slice(&4u32.to_le_bytes());
            let n = 1500 - padding[3];
            let mut output = [0x99; 1501];
            let encoded = tx.encode(&native[..n], &mut output, usize::MAX).unwrap();
            assert_eq!(encoded.length, 1500);
            assert_eq!(output[1500], 0x99);
            assert!(tx.encode(&native[..n + 1], &mut output, 500).is_err());
            let mut decoded = [0x33; 1501];
            assert_eq!(
                rx.decode(&output[..1500], &mut decoded[..n - 1]),
                Err(FrameError::Size)
            );
            assert_eq!(decoded, [0x33; 1501]);
            assert_eq!(rx.decode(&output[..1500], &mut decoded).unwrap().length, n);
            assert_eq!(decoded[..n], native[..n]);
            assert_eq!(decoded[n], 0x33);
        }
    }

    #[test]
    fn bounded_windows_do_not_force_room_for_a_trailer() {
        let p = profile(4, Mode::Normal, false);
        let mut native = [0; 148];
        native[0] = 1;
        for window in [0, 164, 165, 166, 500, usize::MAX] {
            let mut output = [0x81; 190];
            let packet = p.encode(&native, &mut output[..189], window).unwrap();
            assert!(packet.length >= 164);
            assert!(packet.length < window.clamp(165, 189));
            assert!(output[packet.length..].iter().all(|n| *n == 0x81));
        }
    }
    fn check_decoder(rx: &super::WireProfile, wire: &[u8], capacity: usize) -> bool {
        use awg_proxy_rust::protocol::native::NativeMessage;
        let mut output = [0x6d; 1502];
        let result = rx.decode(wire, &mut output[1..=capacity]);
        let written = if let Ok(frame) = result {
            assert!(frame.length <= capacity && frame.length <= 1500);
            let native = NativeMessage::parse(&output[1..=frame.length], 1500).unwrap();
            assert_eq!(native.kind(), frame.kind);
            frame.length
        } else {
            0
        };
        assert_eq!(output[0], 0x6d);
        assert!(output[written + 1..].iter().all(|byte| *byte == 0x6d));
        result.is_ok()
    }

    #[test]
    fn bounded_mutations_respect_the_output_window_for_every_profile() {
        let mut attempts = 0;
        for (id, padding) in PADS.iter().enumerate() {
            for mode in [Mode::Normal, Mode::Reverse] {
                let rx = profile(id, mode, false);
                let mut wire = [0x21; 1501];
                for (offset, start) in padding.iter().copied().enumerate() {
                    let kind = u32::try_from(offset + 1).unwrap();
                    let header = if id == 0 { kind } else { kind * 100 };
                    wire[start..start + 4].copy_from_slice(&header.to_le_bytes());
                    let native = [148, 92, 64, 32][offset];
                    let length = start + native;
                    for size in [0, start, length - 1, length, length + 1, 1500, 1501] {
                        for limit in [0, native - 1, native, 1500] {
                            let ok = check_decoder(&rx, &wire[..size], limit);
                            if size > 1500 || limit == 0 {
                                assert!(!ok);
                            }
                            attempts += 1;
                        }
                    }
                    for pos in [0, start, start + 3, length - 1] {
                        for bit in 0..8 {
                            wire[pos] ^= 1 << bit;
                            check_decoder(&rx, &wire[..length], 1500);
                            wire[pos] ^= 1 << bit;
                            attempts += 1;
                        }
                    }
                    wire[start..start + 4].fill(0x21);
                }
            }
        }
        assert_eq!(attempts, 3360);
    }
}
