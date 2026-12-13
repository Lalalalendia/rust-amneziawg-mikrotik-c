//! Offline codec cost probe. Synthetic inputs only; no service or socket changes.
use std::collections::BTreeMap;
use std::hint::black_box;
use std::time::Instant;

use awg_proxy_rust::config::general::Mode;
use awg_proxy_rust::config::input::ConfigInput;
use awg_proxy_rust::config::profile_set::{ProfileAdmission, ProfileSet};
use awg_proxy_rust::config::validation::JunkBudget;
use awg_proxy_rust::protocol::wire::WireProfile;
use base64::{Engine as _, engine::general_purpose::STANDARD};

const SIZES: [usize; 4] = [64, 512, 1200, 1400];
const PROFILES: [&str; 4] = ["identity", "fixed_pad", "fixed_hp", "range_hp"];
const CORPUS: usize = 64;
const ROUNDS: usize = 256;
const SAMPLES: usize = 5;

fn profile(id: usize, mode: Mode) -> WireProfile {
    let mut values = BTreeMap::new();
    values.insert("AWG_SERVER_PUB".into(), STANDARD.encode([17; 32]));
    values.insert("AWG_CLIENT_PUB".into(), STANDARD.encode([34; 32]));
    values.insert("AWG_JC".into(), "0".into());
    values.insert("AWG_JMIN".into(), "2".into());
    values.insert("AWG_JMAX".into(), "8".into());
    for i in 1..=4 {
        let pad = if id == 0 { 0 } else { 16 };
        let low = if id == 0 { i } else { i * 100 };
        let high = if id == 3 { low + 31 } else { low };
        values.insert(format!("AWG_S{i}"), pad.to_string());
        values.insert(format!("AWG_H{i}"), format!("{low}-{high}"));
    }
    if id >= 2 {
        values.insert("AWG_HEADER_PROTECTION_KEY".into(), "33".repeat(32));
    }
    let profiles = ProfileSet::parse(
        &ConfigInput::new(&values),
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

fn corpus(size: usize) -> Vec<Vec<u8>> {
    (0..CORPUS)
        .map(|i| {
            let mut packet = vec![0x5a; size];
            packet[..4].copy_from_slice(&4u32.to_le_bytes());
            packet[8..16].copy_from_slice(&(i as u64).to_le_bytes());
            packet
        })
        .collect()
}

fn wire_corpus(tx: &WireProfile, rx: &WireProfile, native: &[Vec<u8>]) -> Vec<Vec<u8>> {
    native
        .iter()
        .map(|packet| {
            let mut wire = [0; 1500];
            let encoded = tx.encode(packet, &mut wire, 1500).unwrap();
            let wire = wire[..encoded.length].to_vec();
            let mut restored = [0; 1500];
            let decoded = rx.decode(&wire, &mut restored).unwrap();
            assert_eq!(&restored[..decoded.length], packet.as_slice());
            wire
        })
        .collect()
}

fn timed(tx: &WireProfile, packets: &[Vec<u8>], encode: bool, rounds: usize) -> u128 {
    let mut output = [0; 1500];
    let mut elapsed = 0;
    for _ in 0..rounds {
        let start = Instant::now();
        for input in packets {
            let input = black_box(input.as_slice());
            let frame = if encode {
                tx.encode(input, &mut output, 1500).unwrap()
            } else {
                tx.decode(input, &mut output).unwrap()
            };
            black_box(&output[..frame.length]);
        }
        elapsed += start.elapsed().as_nanos();
    }
    elapsed
}

fn sample(id: usize, size: usize) {
    let tx = profile(id, Mode::Normal);
    let rx = profile(id, Mode::Reverse);
    let native = corpus(size);
    let wire = wire_corpus(&tx, &rx, &native);
    let count = CORPUS * ROUNDS;
    for (name, codec, packets, encode) in [
        ("encode", &tx, &native, true),
        ("decode", &rx, &wire, false),
    ] {
        black_box(timed(codec, packets, encode, 4));
        for repetition in 0..SAMPLES {
            let ns = timed(codec, packets, encode, ROUNDS);
            println!(
                "{},{size},{},{name},{repetition},{count},{ns}",
                PROFILES[id],
                wire[0].len()
            );
        }
    }
}

fn main() {
    println!("profile,native_bytes,wire_bytes,operation,repetition,packets,elapsed_ns");
    for (id, _) in PROFILES.iter().enumerate() {
        for size in SIZES {
            sample(id, size);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_probe_profiles_restore_the_synthetic_corpus() {
        for (id, _) in PROFILES.iter().enumerate() {
            let tx = profile(id, Mode::Normal);
            let rx = profile(id, Mode::Reverse);
            for size in SIZES {
                let wire = wire_corpus(&tx, &rx, &corpus(size));
                let expected = size + if id == 0 { 0 } else { 16 };
                assert_eq!(wire.len(), CORPUS);
                assert!(wire.iter().all(|packet| packet.len() == expected));
            }
        }
    }
}
