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
    AllocationControl,
}

impl Operation {
    const fn name(self) -> &'static str {
        match self {
            Self::Hash => "hash",
            Self::Mac => "mac",
            Self::Stream => "stream",
            Self::AllocationControl => "control",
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
            Self::AllocationControl => {
                let allocation = black_box(Box::new([data[0]; 256]));
                Ok(u64::from(black_box(allocation[0])))
            }
        }
    }
}

fn measure(
    operation: Operation,
    length: usize,
    iterations: u32,
) -> Result<(), StreamExhausted> {
    let mut data = [0u8; 4096];
    for (byte, value) in data.iter_mut().zip((0..=u8::MAX).cycle()) {
        *byte = value;
    }
    let mut checksum = 0u64;
    let start = Instant::now();
    for _ in 0..iterations {
        data[0] = data[0].wrapping_add(1);
        checksum += operation.sample(&mut data[..length])?;
    }
    let elapsed = start.elapsed().as_nanos();
    println!(
        "{}\t{length}\t{iterations}\t{elapsed}\t{checksum}",
        operation.name()
    );
    Ok(())
}

fn allocation_case(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let [flag, operation, length, iterations] = args else {
        return Err("invalid measurement arguments".into());
    };
    if flag != "--alloc" {
        return Err("invalid measurement mode".into());
    }
    let operation = match operation.as_str() {
        "hash" => Operation::Hash,
        "mac" => Operation::Mac,
        "stream" => Operation::Stream,
        "control" => Operation::AllocationControl,
        _ => return Err("invalid operation".into()),
    };
    let length: usize = length.parse()?;
    if !SIZES.contains(&length) {
        return Err("unsupported measurement size".into());
    }
    let iterations = match iterations.as_str() {
        "0001" => 1,
        "1000" => 1000,
        _ => return Err("unsupported measurement count".into()),
    };
    measure(operation, length, iterations)?;
    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if !args.is_empty() {
        return allocation_case(&args);
    }
    for operation in [Operation::Hash, Operation::Mac, Operation::Stream] {
        for length in SIZES {
            measure(operation, length, ITERATIONS)?;
        }
    }
    Ok(())
}
