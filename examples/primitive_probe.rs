//! Offline synthetic primitive measurement. Never processes user traffic.

use std::hint::black_box;
use std::time::Instant;

use awg_proxy_rust::crypto::hash::{blake2s128_mac, blake2s256};
use awg_proxy_rust::crypto::stream::{StreamExhausted, apply_at};

const ITERATIONS: u32 = 10_000;
const SIZES: [usize; 3] = [64, 1024, 4096];
const KEY: [u8; 32] = [0x5a; 32];
const NONCE: [u8; 12] = [0x23; 12];

#[derive(Clone, Copy)]
enum Operation {
    Hash,
    Mac,
    Stream,
}

impl Operation {
    const fn name(self) -> &'static str {
        match self {
            Self::Hash => "hash",
            Self::Mac => "mac",
            Self::Stream => "stream",
        }
    }

    fn sample(self, data: &mut [u8]) -> Result<u64, StreamExhausted> {
        match self {
            Self::Hash => {
                let output = black_box(blake2s256(black_box(data)));
                Ok(u64::from(output[0]) + u64::from(output[31]))
            }
            Self::Mac => {
                let output = black_box(blake2s128_mac(&KEY, black_box(data)));
                Ok(u64::from(output[0]) + u64::from(output[15]))
            }
            Self::Stream => {
                apply_at(&KEY, &NONCE, 0, black_box(data))?;
                let data = black_box(data);
                Ok(u64::from(data[0]) + u64::from(data[data.len() - 1]))
            }
        }
    }
}

fn measure(operation: Operation, length: usize) -> Result<(), StreamExhausted> {
    let mut data = [0u8; 4096];
    for (byte, value) in data.iter_mut().zip((0..=u8::MAX).cycle()) {
        *byte = value;
    }
    let mut checksum = 0u64;
    let start = Instant::now();
    for _ in 0..ITERATIONS {
        data[0] = data[0].wrapping_add(1);
        checksum += operation.sample(&mut data[..length])?;
    }
    let elapsed = start.elapsed().as_nanos();
    println!(
        "{}\t{length}\t{ITERATIONS}\t{elapsed}\t{checksum}",
        operation.name()
    );
    Ok(())
}

fn main() -> Result<(), StreamExhausted> {
    for operation in [Operation::Hash, Operation::Mac, Operation::Stream] {
        for length in SIZES {
            measure(operation, length)?;
        }
    }
    Ok(())
}
